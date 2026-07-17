// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_session_store.h"

#include <array>
#include <limits>
#include <string>
#include <string_view>
#include <utility>

#include "base/files/file_util.h"
#include "base/files/important_file_writer.h"
#include "base/functional/bind.h"
#include "base/location.h"
#include "base/no_destructor.h"
#include "base/path_service.h"
#include "base/strings/string_view_util.h"
#include "base/task/task_traits.h"
#include "base/task/thread_pool.h"
#include "base/time/time.h"
#include "chrome/common/chrome_paths.h"
#include "crypto/hash.h"

namespace tangent {

namespace {

constexpr uint32_t kEnvelopeMagic = 0x54414e47; // "TANG"
constexpr uint32_t kEnvelopeVersion = 1;
constexpr uint32_t kCurrentSchemaVersion = 3;
constexpr uint32_t kMinimumReaderVersion = 3;
constexpr char kCutoverMarkerContents[] = "tangent-workspace-session-v1\n";
// A corrupt length prefix must not make startup allocate without bound. This
// comfortably accommodates hundreds of tabs at Chromium's per-navigation
// persistence limit while keeping malformed input finite.
constexpr size_t kMaxSerializedEnvelopeSize = 256 * 1024 * 1024;

base::FilePath UserDataDirectory() {
  base::FilePath user_data_dir;
  if (!base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    return base::FilePath();
  }
  return user_data_dir;
}

scoped_refptr<base::SequencedTaskRunner> CreateIoTaskRunner() {
  return base::ThreadPool::CreateSequencedTaskRunner(
      {base::MayBlock(), base::TaskPriority::USER_VISIBLE,
       base::TaskShutdownBehavior::BLOCK_SHUTDOWN});
}

std::string DigestString(std::string_view payload) {
  const std::array<uint8_t, crypto::hash::kSha256Size> digest =
      crypto::hash::Sha256(payload);
  return std::string(base::as_string_view(digest));
}

} // namespace

TangentSessionStore::TangentSessionStore()
    : TangentSessionStore(UserDataDirectory(), CreateIoTaskRunner()) {}

TangentSessionStore::TangentSessionStore(
    base::FilePath storage_dir,
    scoped_refptr<base::SequencedTaskRunner> io_task_runner)
    : storage_dir_(std::move(storage_dir)),
      io_task_runner_(io_task_runner ? std::move(io_task_runner)
                                     : CreateIoTaskRunner()) {}

TangentSessionStore::~TangentSessionStore() = default;

// static
TangentSessionStore *TangentSessionStore::GetInstance() {
  static base::NoDestructor<TangentSessionStore> store;
  return store.get();
}

// static
std::unique_ptr<TangentSessionStore> TangentSessionStore::CreateForTesting(
    base::FilePath storage_dir,
    scoped_refptr<base::SequencedTaskRunner> io_task_runner) {
  return std::unique_ptr<TangentSessionStore>(new TangentSessionStore(
      std::move(storage_dir), std::move(io_task_runner)));
}

base::FilePath
TangentSessionStore::StoragePathForGeneration(size_t generation) const {
  DCHECK_LT(generation, 2u);
  if (storage_dir_.empty()) {
    return base::FilePath();
  }
  return storage_dir_.AppendASCII(generation == 0 ? "TangentSession.0.pb"
                                                  : "TangentSession.1.pb");
}

base::FilePath TangentSessionStore::CutoverMarkerPath() const {
  return storage_dir_.empty()
             ? base::FilePath()
             : storage_dir_.AppendASCII("TangentSession.cutover");
}

bool TangentSessionStore::HasAuthoritativeCutover() const {
  std::string contents;
  const base::FilePath path = CutoverMarkerPath();
  return !path.empty() && base::ReadFileToString(path, &contents) &&
         contents == kCutoverMarkerContents;
}

bool TangentSessionStore::MarkAuthoritativeCutover() const {
  if (HasAuthoritativeCutover()) {
    return true;
  }
  const base::FilePath path = CutoverMarkerPath();
  return !path.empty() && base::ImportantFileWriter::WriteFileAtomically(
                              path, kCutoverMarkerContents);
}

std::optional<proto::WorkspaceSnapshot>
TangentSessionStore::ReadGeneration(size_t generation) const {
  const base::FilePath path = StoragePathForGeneration(generation);
  std::string serialized;
  if (path.empty() || !base::ReadFileToStringWithMaxSize(
                          path, &serialized, kMaxSerializedEnvelopeSize)) {
    return std::nullopt;
  }

  proto::WorkspaceEnvelope envelope;
  if (!envelope.ParseFromString(serialized) ||
      envelope.magic() != kEnvelopeMagic ||
      envelope.envelope_version() != kEnvelopeVersion ||
      envelope.sequence() == 0 ||
      envelope.sha256().size() != crypto::hash::kSha256Size ||
      envelope.payload().size() > kMaxSerializedEnvelopeSize ||
      envelope.sha256() != DigestString(envelope.payload())) {
    return std::nullopt;
  }

  proto::WorkspaceSnapshot snapshot;
  if (!snapshot.ParseFromString(envelope.payload()) ||
      snapshot.sequence() != envelope.sequence() ||
      snapshot.schema_version() == 0 ||
      snapshot.minimum_reader_version() == 0 ||
      snapshot.schema_version() < snapshot.minimum_reader_version() ||
      snapshot.minimum_reader_version() > kCurrentSchemaVersion) {
    return std::nullopt;
  }
  return snapshot;
}

std::optional<proto::WorkspaceSnapshot> TangentSessionStore::LoadLatest() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  has_loaded_ = true;
  std::optional<proto::WorkspaceSnapshot> first = ReadGeneration(0);
  std::optional<proto::WorkspaceSnapshot> second = ReadGeneration(1);
  std::optional<proto::WorkspaceSnapshot> latest;
  if (first && second) {
    latest = first->sequence() >= second->sequence() ? std::move(first)
                                                     : std::move(second);
  } else {
    latest = first ? std::move(first) : std::move(second);
  }
  if (latest && latest->sequence() >= next_sequence_) {
    next_sequence_ = latest->sequence() == std::numeric_limits<uint64_t>::max()
                         ? latest->sequence()
                         : latest->sequence() + 1;
  }
  return latest;
}

// static
bool TangentSessionStore::WriteEnvelope(const base::FilePath &path,
                                        std::string serialized_envelope) {
  return !path.empty() && base::ImportantFileWriter::WriteFileAtomically(
                              path, serialized_envelope);
}

void TangentSessionStore::Write(proto::WorkspaceSnapshot snapshot,
                                WriteCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  // Loading is normally an explicit startup step. Preserve monotonic sequence
  // numbers even if a caller writes first, rather than silently replacing an
  // existing generation with sequence 1.
  if (!has_loaded_) {
    LoadLatest();
  }
  if (next_sequence_ == std::numeric_limits<uint64_t>::max()) {
    if (callback) {
      std::move(callback).Run(false);
    }
    return;
  }
  const uint64_t sequence = next_sequence_++;
  snapshot.set_schema_version(kCurrentSchemaVersion);
  snapshot.set_minimum_reader_version(kMinimumReaderVersion);
  snapshot.set_sequence(sequence);
  snapshot.set_written_at_micros(
      base::Time::Now().ToDeltaSinceWindowsEpoch().InMicroseconds());

  if (snapshot.ByteSizeLong() > kMaxSerializedEnvelopeSize) {
    if (callback) {
      std::move(callback).Run(false);
    }
    return;
  }
  std::string payload;
  if (!snapshot.SerializeToString(&payload)) {
    if (callback) {
      std::move(callback).Run(false);
    }
    return;
  }
  if (payload.size() > kMaxSerializedEnvelopeSize) {
    if (callback) {
      std::move(callback).Run(false);
    }
    return;
  }

  proto::WorkspaceEnvelope envelope;
  envelope.set_magic(kEnvelopeMagic);
  envelope.set_envelope_version(kEnvelopeVersion);
  envelope.set_sequence(sequence);
  envelope.set_sha256(DigestString(payload));
  envelope.set_payload(std::move(payload));
  if (envelope.ByteSizeLong() > kMaxSerializedEnvelopeSize) {
    if (callback) {
      std::move(callback).Run(false);
    }
    return;
  }
  std::string serialized_envelope;
  if (!envelope.SerializeToString(&serialized_envelope)) {
    if (callback) {
      std::move(callback).Run(false);
    }
    return;
  }
  if (serialized_envelope.size() > kMaxSerializedEnvelopeSize) {
    if (callback) {
      std::move(callback).Run(false);
    }
    return;
  }

  const base::FilePath path = StoragePathForGeneration(sequence % 2);
  WriteCallback reply = callback
                            ? std::move(callback)
                            : base::BindOnce([](bool /* write_succeeded */) {});
  io_task_runner_->PostTaskAndReplyWithResult(
      FROM_HERE,
      base::BindOnce(&TangentSessionStore::WriteEnvelope, path,
                     std::move(serialized_envelope)),
      std::move(reply));
}

} // namespace tangent
