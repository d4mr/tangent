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
                      [](bool *succeeded, base::OnceClosure quit, bool result) {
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
                     const proto::WorkspaceEnvelope &envelope) {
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

TEST_F(TangentSessionStoreTest, AuthoritativeCutoverMarkerIsMonotonic) {
  EXPECT_FALSE(store_->HasAuthoritativeCutover());
  ASSERT_TRUE(store_->MarkAuthoritativeCutover());
  EXPECT_TRUE(store_->HasAuthoritativeCutover());

  ASSERT_TRUE(base::WriteFile(GenerationPath(0), "corrupt generation"));
  ASSERT_TRUE(base::WriteFile(GenerationPath(1), "also corrupt"));
  EXPECT_FALSE(store_->LoadLatest());
  EXPECT_TRUE(store_->HasAuthoritativeCutover());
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
  proto::ClosedEntrySnapshot *closed = snapshot.add_closed_entries();
  closed->set_closed_entry_uuid("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
  closed->set_original_space_uuid("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb");
  closed->set_original_index(7);
  closed->set_closed_at_micros(123456789);
  closed->set_reason("historical");
  proto::TabSnapshot *tab = closed->mutable_tab();
  tab->set_tab_uuid("cccccccc-cccc-4ccc-8ccc-cccccccccccc");
  tab->set_profile_key("Profile 2");
  tab->set_space_uuid(closed->original_space_uuid());
  tab->set_session_storage_namespace_id("namespace-id");
  tab->set_selected_navigation_index(3);
  tab->set_lifecycle(proto::TAB_LIFECYCLE_CLOSED);
  tab->add_navigations()->set_pickle("serialized-navigation");

  ASSERT_TRUE(WriteAndWait(std::move(snapshot)));
  std::unique_ptr<TangentSessionStore> reloaded =
      TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  std::optional<proto::WorkspaceSnapshot> latest = reloaded->LoadLatest();
  ASSERT_TRUE(latest);
  ASSERT_EQ(latest->closed_entries_size(), 1);
  const proto::ClosedEntrySnapshot &restored = latest->closed_entries(0);
  EXPECT_EQ(restored.closed_entry_uuid(),
            "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
  EXPECT_EQ(restored.original_space_uuid(),
            "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb");
  EXPECT_EQ(restored.original_index(), 7u);
  EXPECT_EQ(restored.tab().tab_uuid(), "cccccccc-cccc-4ccc-8ccc-cccccccccccc");
  EXPECT_EQ(restored.tab().profile_key(), "Profile 2");
  EXPECT_EQ(restored.tab().session_storage_namespace_id(), "namespace-id");
  EXPECT_EQ(restored.tab().lifecycle(), proto::TAB_LIFECYCLE_CLOSED);
  ASSERT_EQ(restored.tab().navigations_size(), 1);
  EXPECT_EQ(restored.tab().navigations(0).pickle(), "serialized-navigation");
}

TEST_F(TangentSessionStoreTest,
       UnloadedSavedLifecycleAndRecoveryPayloadRoundTrip) {
  proto::WorkspaceSnapshot snapshot = MakeSnapshot("authoritative");
  proto::TabSnapshot *tab = snapshot.add_tabs();
  tab->set_tab_uuid("dddddddd-dddd-4ddd-8ddd-dddddddddddd");
  tab->set_profile_key("Default");
  tab->set_space_uuid("eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee");
  tab->set_saved_guid("ffffffff-ffff-4fff-8fff-ffffffffffff");
  tab->set_pinned(true);
  tab->set_fallback_url("https://example.test/saved");
  tab->set_fallback_title("Saved recovery");
  tab->set_lifecycle(proto::TAB_LIFECYCLE_SAVED_UNLOADED);

  ASSERT_TRUE(WriteAndWait(std::move(snapshot)));
  std::unique_ptr<TangentSessionStore> reloaded =
      TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  std::optional<proto::WorkspaceSnapshot> latest = reloaded->LoadLatest();
  ASSERT_TRUE(latest);
  ASSERT_EQ(latest->tabs_size(), 1);
  EXPECT_EQ(latest->tabs(0).lifecycle(), proto::TAB_LIFECYCLE_SAVED_UNLOADED);
  EXPECT_EQ(latest->tabs(0).fallback_url(), "https://example.test/saved");
  EXPECT_EQ(latest->tabs(0).fallback_title(), "Saved recovery");
  EXPECT_TRUE(latest->tabs(0).pinned());
}

TEST_F(TangentSessionStoreTest, NativeTopologyMetadataRoundTrips) {
  proto::WorkspaceSnapshot snapshot = MakeSnapshot("authoritative");
  proto::SpaceSnapshot *space = snapshot.add_spaces();
  space->set_space_uuid("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
  space->set_profile_key("Default");
  space->add_ordered_tab_uuids("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb");
  space->add_ordered_tab_uuids("cccccccc-cccc-4ccc-8ccc-cccccccccccc");
  space->add_saved_recovery_tab_uuids("dddddddd-dddd-4ddd-8ddd-dddddddddddd");
  space->set_active_tab_uuid("cccccccc-cccc-4ccc-8ccc-cccccccccccc");
  proto::TabGroupSnapshot *group = space->add_tab_groups();
  group->set_restore_id("snapshot-group");
  group->set_title("Research 有");
  group->set_color(3);
  group->set_collapsed(true);
  group->set_saved_guid("eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee");
  proto::SplitSnapshot *split = space->add_splits();
  split->set_primary_tab_uuid("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb");
  split->set_secondary_tab_uuid("cccccccc-cccc-4ccc-8ccc-cccccccccccc");
  split->set_ratio(0.73);
  split->set_layout(proto::SPLIT_LAYOUT_STACKED);

  proto::TabSnapshot *primary = snapshot.add_tabs();
  primary->set_tab_uuid("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb");
  primary->set_profile_key("Default");
  primary->set_space_uuid(space->space_uuid());
  primary->set_lifecycle(proto::TAB_LIFECYCLE_LIVE);
  primary->set_group_restore_id("snapshot-group");
  primary->set_opener_tab_uuid("cccccccc-cccc-4ccc-8ccc-cccccccccccc");
  primary->set_user_agent_override("Tangent test UA");
  primary->set_user_agent_metadata_override("opaque client hints");

  proto::TabSnapshot *secondary = snapshot.add_tabs();
  secondary->set_tab_uuid("cccccccc-cccc-4ccc-8ccc-cccccccccccc");
  secondary->set_profile_key("Default");
  secondary->set_space_uuid(space->space_uuid());
  secondary->set_lifecycle(proto::TAB_LIFECYCLE_LIVE);
  secondary->set_group_restore_id("snapshot-group");

  proto::TabSnapshot *saved = snapshot.add_tabs();
  saved->set_tab_uuid("dddddddd-dddd-4ddd-8ddd-dddddddddddd");
  saved->set_profile_key("Default");
  saved->set_space_uuid(space->space_uuid());
  saved->set_saved_guid("ffffffff-ffff-4fff-8fff-ffffffffffff");
  saved->set_lifecycle(proto::TAB_LIFECYCLE_SAVED_UNLOADED);

  ASSERT_TRUE(WriteAndWait(std::move(snapshot)));
  std::unique_ptr<TangentSessionStore> reloaded =
      TangentSessionStore::CreateForTesting(storage_dir_.GetPath());
  std::optional<proto::WorkspaceSnapshot> latest = reloaded->LoadLatest();
  ASSERT_TRUE(latest);
  ASSERT_EQ(latest->spaces_size(), 1);
  ASSERT_EQ(latest->tabs_size(), 3);
  EXPECT_EQ(latest->spaces(0).active_tab_uuid(),
            "cccccccc-cccc-4ccc-8ccc-cccccccccccc");
  ASSERT_EQ(latest->spaces(0).tab_groups_size(), 1);
  EXPECT_EQ(latest->spaces(0).tab_groups(0).title(), "Research 有");
  ASSERT_EQ(latest->spaces(0).splits_size(), 1);
  EXPECT_EQ(latest->spaces(0).splits(0).layout(), proto::SPLIT_LAYOUT_STACKED);
  EXPECT_DOUBLE_EQ(latest->spaces(0).splits(0).ratio(), 0.73);
  ASSERT_EQ(latest->spaces(0).saved_recovery_tab_uuids_size(), 1);
  EXPECT_EQ(latest->tabs(0).opener_tab_uuid(),
            "cccccccc-cccc-4ccc-8ccc-cccccccccccc");
  EXPECT_EQ(latest->tabs(0).user_agent_override(), "Tangent test UA");
  EXPECT_TRUE(latest->tabs(0).has_user_agent_metadata_override());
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
  snapshot.set_schema_version(4);
  snapshot.set_minimum_reader_version(4);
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

} // namespace

} // namespace tangent
