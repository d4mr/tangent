// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_SYNC_CATALOG_TEST_H_
#define TANGENT_BROWSER_SYNC_SYNC_CATALOG_TEST_H_

#include <array>
#include <deque>

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/test/bind.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"
#include "components/sync/protocol/entity_metadata.pb.h"
#include "content/public/test/browser_task_environment.h"
#include "content/public/test/test_content_client_initializer.h"
#include "tangent/browser/sync/catalog_recorder.h"
#include "tangent/browser/sync/sync_test_support.h"

namespace tangent::sync_test {

extern "C" Account* sync_test_catalog(const char*);
extern "C" bool sync_test_catalog_id(const Account*,
                                     const char*,
                                     const char*,
                                     char*,
                                     size_t);
extern "C" size_t sync_test_device(const Account*, char*, size_t);
extern "C" bool sync_test_entry(const Account*,
                                const char*,
                                const char*,
                                const char*);

inline constexpr char kOne[] = "30000000-0000-4000-8000-000000000001";
inline constexpr char kTwo[] = "30000000-0000-4000-8000-000000000002";
inline constexpr char kThree[] = "30000000-0000-4000-8000-000000000003";
inline constexpr auto kCuts =
    std::array{Cut::kBeforeCommit, Cut::kBeforeConfirmation,
               Cut::kAfterConfirmation, Cut::kBeforeGive, Cut::kAfterGive};

class CatalogTest : public testing::Test {
 protected:
  using Result = SyncConnection::Result;
  CatalogTest(const char* kind, uint32_t store);
  ~CatalogTest() override;
  enum class Op { kJoin, kAdd, kChange, kErase };
  virtual void Open() = 0;
  virtual void Close() = 0;
  virtual CatalogRecorder& Recorder() = 0;
  virtual void Put(std::string id, std::string name) = 0;
  virtual void Erase(std::string id) = 0;
  virtual std::vector<std::string> Titles() = 0;
  virtual base::DictValue Disk() = 0;
  virtual base::FilePath File() = 0;
  virtual std::string RemoteValue(std::string name) = 0;
  virtual std::string LocalId(std::string title) = 0;

  AccountPtr New();
  void SetUp() override;
  void TearDown() override;
  void Start(base::ScopedClosureRunner stopped = {});
  void Wait(Result expected = Result::kDelivered);
  void Sync();
  void Stop();
  void Restart(bool empty = false);
  void Switch();
  void Pause(Cut cut);
  std::string Shared(const std::string& title);
  void Remote(std::string id, std::string title);
  std::string Key(const std::string& id);
  base::DictValue ReadFile();
  sync_pb::EntityMetadata Entry(std::string id);
  std::string Token();
  void Interrupt(Op op, Cut cut);
  void StopWhileLoading();
  void IncomingDeletion(bool before);
  void Offline();
  void Conflict(bool erase);
  void LostCreation();
  void Late();
  void Retry();
  void Loss(bool damage);
  void CorruptMarker(std::string path);
  void EmptyAccount();
  void Incoming();
  void DeletedBeforeEdit();
  void FirstDropsUnsentDeletion();
  void RejectPartialBatch();

  const char* const kind;
  const uint32_t store;
  SyncChannel::Profiles profiles;
  content::BrowserTaskEnvironment tasks;
  content::TestContentClientInitializer clients;
  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(15)};
  base::ScopedTempDir dir;
  AccountPtr account{nullptr, sync_test_drop}, peer{nullptr, sync_test_drop};
  base::FilePath root, other;
  raw_ptr<Observed> trace = nullptr;
  raw_ptr<syncer::DataTypeController> control = nullptr;
  std::unique_ptr<SyncConnection> connection;
  base::OnceClosure waiting;
  std::deque<std::pair<Result, std::string>> results;
};

}  // namespace tangent::sync_test
#endif  // TANGENT_BROWSER_SYNC_SYNC_CATALOG_TEST_H_
