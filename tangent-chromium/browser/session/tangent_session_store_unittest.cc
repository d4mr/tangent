// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_session_store.h"

#include <array>
#include <cstdint>
#include <memory>
#include <string>
#include <string_view>
#include <utility>

#include "base/files/file_path.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/bind.h"
#include "base/run_loop.h"
#include "base/strings/string_view_util.h"
#include "base/test/task_environment.h"
#include "crypto/hash.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {

namespace {

constexpr char kGenerationZeroFilename[] = "TangentSession.0.pb";
constexpr char kGenerationOneFilename[] = "TangentSession.1.pb";

std::string DigestString(std::string_view payload) {
  const std::array<uint8_t, crypto::hash::kSha256Size> digest =
      crypto::hash::Sha256(payload);
  return std::string(base::as_string_view(digest));
}

proto::WorkspaceSnapshot MakeSnapshot(std::string migration_state) {
  proto::WorkspaceSnapshot snapshot;
  snapshot.set_migration_state(std::move(migration_state));
  return snapshot;
}

class TangentSessionStoreTest : public testing::Test {
 protected:
  void SetUp() override {
    ASSERT_TRUE(storage_dir_.CreateUniqueTempDir());
    store_ = TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  }

  bool WriteAndWait(proto::WorkspaceSnapshot snapshot) {
    bool succeeded = false;
    base::RunLoop run_loop;
    store_->Write(std::move(snapshot),
                  base::BindOnce(
                      [](bool* succeeded, base::OnceClosure quit, bool result) {
                        *succeeded = result;
                        std::move(quit).Run();
                      },
                      &succeeded, run_loop.QuitClosure()));
    run_loop.Run();
    return succeeded;
  }

  base::FilePath GenerationPath(size_t generation) const {
    return storage_dir_.GetPath().AppendASCII(
        generation == 0 ? kGenerationZeroFilename : kGenerationOneFilename);
  }

  proto::WorkspaceEnvelope ReadEnvelope(size_t generation) const {
    std::string serialized;
    EXPECT_TRUE(
        base::ReadFileToString(GenerationPath(generation), &serialized));
    proto::WorkspaceEnvelope envelope;
    EXPECT_TRUE(envelope.ParseFromString(serialized));
    return envelope;
  }

  void WriteEnvelope(size_t generation,
                     const proto::WorkspaceEnvelope& envelope) {
    std::string serialized;
    ASSERT_TRUE(envelope.SerializeToString(&serialized));
    ASSERT_TRUE(base::WriteFile(GenerationPath(generation), serialized));
  }

  base::test::TaskEnvironment task_environment_;
  base::ScopedTempDir storage_dir_;
  std::unique_ptr<TangentSessionStore> store_;
};

TEST_F(TangentSessionStoreTest, EmptyStoreStartsAtSequenceOne) {
  EXPECT_FALSE(store_->LoadLatest());
  EXPECT_EQ(store_->next_sequence_for_testing(), 1u);
}

TEST_F(TangentSessionStoreTest, AlternatesGenerationsAndLoadsNewest) {
  ASSERT_TRUE(WriteAndWait(MakeSnapshot("first")));
  EXPECT_FALSE(base::PathExists(GenerationPath(0)));
  EXPECT_TRUE(base::PathExists(GenerationPath(1)));

  ASSERT_TRUE(WriteAndWait(MakeSnapshot("second")));
  EXPECT_TRUE(base::PathExists(GenerationPath(0)));

  std::unique_ptr<TangentSessionStore> reloaded =
      TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  std::optional<proto::WorkspaceSnapshot> latest = reloaded->LoadLatest();
  ASSERT_TRUE(latest);
  EXPECT_EQ(latest->sequence(), 2u);
  EXPECT_EQ(latest->migration_state(), "second");
  EXPECT_NE(latest->written_at_micros(), 0);
  EXPECT_EQ(reloaded->next_sequence_for_testing(), 3u);
}

TEST_F(TangentSessionStoreTest, WriteBeforeExplicitLoadPreservesSequence) {
  ASSERT_TRUE(WriteAndWait(MakeSnapshot("first-process")));

  store_ = TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  ASSERT_TRUE(WriteAndWait(MakeSnapshot("second-process")));

  std::unique_ptr<TangentSessionStore> reloaded =
      TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  std::optional<proto::WorkspaceSnapshot> latest = reloaded->LoadLatest();
  ASSERT_TRUE(latest);
  EXPECT_EQ(latest->sequence(), 2u);
  EXPECT_EQ(latest->migration_state(), "second-process");
}

TEST_F(TangentSessionStoreTest, ClosedEntryRoundTripsWithoutLosingIdentity) {
  proto::WorkspaceSnapshot snapshot = MakeSnapshot("authoritative");
  proto::ClosedEntrySnapshot* closed = snapshot.add_closed_entries();
  closed->set_closed_entry_uuid("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
  closed->set_original_space_uuid("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb");
  closed->set_original_index(7);
  closed->set_closed_at_micros(123456789);
  closed->set_reason("historical");
  proto::TabSnapshot* tab = closed->mutable_tab();
  tab->set_tab_uuid("cccccccc-cccc-4ccc-8ccc-cccccccccccc");
  tab->set_profile_key("Profile 2");
  tab->set_space_uuid(closed->original_space_uuid());
  tab->set_session_storage_namespace_id("namespace-id");
  tab->set_selected_navigation_index(3);
  tab->add_navigations()->set_pickle("serialized-navigation");

  ASSERT_TRUE(WriteAndWait(std::move(snapshot)));
  std::unique_ptr<TangentSessionStore> reloaded =
      TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  std::optional<proto::WorkspaceSnapshot> latest = reloaded->LoadLatest();
  ASSERT_TRUE(latest);
  ASSERT_EQ(latest->closed_entries_size(), 1);
  const proto::ClosedEntrySnapshot& restored = latest->closed_entries(0);
  EXPECT_EQ(restored.closed_entry_uuid(),
            "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
  EXPECT_EQ(restored.original_space_uuid(),
            "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb");
  EXPECT_EQ(restored.original_index(), 7u);
  EXPECT_EQ(restored.tab().tab_uuid(), "cccccccc-cccc-4ccc-8ccc-cccccccccccc");
  EXPECT_EQ(restored.tab().profile_key(), "Profile 2");
  EXPECT_EQ(restored.tab().session_storage_namespace_id(), "namespace-id");
  ASSERT_EQ(restored.tab().navigations_size(), 1);
  EXPECT_EQ(restored.tab().navigations(0).pickle(), "serialized-navigation");
}

TEST_F(TangentSessionStoreTest, FallsBackWhenNewestGenerationIsCorrupt) {
  ASSERT_TRUE(WriteAndWait(MakeSnapshot("recovery-point")));
  ASSERT_TRUE(WriteAndWait(MakeSnapshot("newest")));
  ASSERT_TRUE(base::WriteFile(GenerationPath(0), "not a protobuf"));

  std::unique_ptr<TangentSessionStore> reloaded =
      TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  std::optional<proto::WorkspaceSnapshot> latest = reloaded->LoadLatest();
  ASSERT_TRUE(latest);
  EXPECT_EQ(latest->sequence(), 1u);
  EXPECT_EQ(latest->migration_state(), "recovery-point");
  EXPECT_EQ(reloaded->next_sequence_for_testing(), 2u);
}

TEST_F(TangentSessionStoreTest, RejectsChecksumMismatch) {
  ASSERT_TRUE(WriteAndWait(MakeSnapshot("untampered")));
  proto::WorkspaceEnvelope envelope = ReadEnvelope(1);
  envelope.mutable_payload()->append("tampered");
  WriteEnvelope(1, envelope);

  std::unique_ptr<TangentSessionStore> reloaded =
      TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  EXPECT_FALSE(reloaded->LoadLatest());
}

TEST_F(TangentSessionStoreTest, RejectsUnsupportedMinimumReaderVersion) {
  ASSERT_TRUE(WriteAndWait(MakeSnapshot("future")));
  proto::WorkspaceEnvelope envelope = ReadEnvelope(1);
  proto::WorkspaceSnapshot snapshot;
  ASSERT_TRUE(snapshot.ParseFromString(envelope.payload()));
  snapshot.set_schema_version(2);
  snapshot.set_minimum_reader_version(2);
  ASSERT_TRUE(snapshot.SerializeToString(envelope.mutable_payload()));
  envelope.set_sha256(DigestString(envelope.payload()));
  WriteEnvelope(1, envelope);

  std::unique_ptr<TangentSessionStore> reloaded =
      TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  EXPECT_FALSE(reloaded->LoadLatest());
}

TEST_F(TangentSessionStoreTest, RejectsEnvelopeSnapshotSequenceMismatch) {
  ASSERT_TRUE(WriteAndWait(MakeSnapshot("mismatched")));
  proto::WorkspaceEnvelope envelope = ReadEnvelope(1);
  proto::WorkspaceSnapshot snapshot;
  ASSERT_TRUE(snapshot.ParseFromString(envelope.payload()));
  snapshot.set_sequence(envelope.sequence() + 1);
  ASSERT_TRUE(snapshot.SerializeToString(envelope.mutable_payload()));
  envelope.set_sha256(DigestString(envelope.payload()));
  WriteEnvelope(1, envelope);

  std::unique_ptr<TangentSessionStore> reloaded =
      TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  EXPECT_FALSE(reloaded->LoadLatest());
}

}  // namespace

}  // namespace tangent
