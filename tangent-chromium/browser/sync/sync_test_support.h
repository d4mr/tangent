// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_SYNC_TEST_SUPPORT_H_
#define TANGENT_BROWSER_SYNC_SYNC_TEST_SUPPORT_H_

#include <optional>

#include "base/functional/bind.h"
#include "base/task/sequenced_task_runner.h"
#include "components/sync/protocol/sync_entity.pb.h"
#include "tangent/browser/sync/sync_connection.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::sync_test {

struct Account;
extern "C" {
Account* sync_test_new(const char* path);
void sync_test_drop(Account*);
const SyncPort* sync_test_port(const Account*);
void sync_test_restart(Account*, bool empty);
void sync_test_remote(const Account*, const char* password);
void sync_test_fault(const Account*, bool fail);
Account* sync_test_peer(const Account*, const char* path);
void sync_test_flush(const Account*);
size_t sync_test_count(const Account*, const char* kind);
void sync_test_change(const Account*,
                      const char* kind,
                      const char* name,
                      const char* value);
bool sync_test_record(const Account*,
                      bool second,
                      const char* kind,
                      const char* name,
                      const char* fields);
bool sync_test_has(const Account*, bool second, const char* password);
}

using AccountPtr = std::unique_ptr<Account, decltype(&sync_test_drop)>;

constexpr char kProfile[] = "10000000-0000-4000-8000-000000000001";
constexpr char kSecond[] = "10000000-0000-4000-8000-000000000002";

// Pause at the public channel boundary, never inside a store transaction.
// Tests can inject a deferred hash or a wait before dispatch.
class Observed final : public SyncChannel {
 public:
  explicit Observed(std::unique_ptr<SyncChannel> channel);
  ~Observed() override;

  bool Listen(Receive receive) override;
  bool Active() const override;
  bool Send(Request request, int64_t marker, const Batch& data) override;

  void Signal(Reply reply = Reply::kReady) { receive_.Run(reply, 0, {}); }

  std::vector<sync_pb::SyncEntity> commits;
  int updates = 0;
  int signals = 0;
  bool defer = false;
  base::RepeatingClosure on_commit;
  std::optional<Request> pause_request;
  std::optional<Reply> pause_reply;
  base::OnceClosure incoming;
  base::OnceClosure reached;
  base::OnceClosure paused;

 private:
  void Forward(Request request, int64_t marker, Batch data);
  void ReplyReceived(Reply reply, int64_t number, Batch data);

  std::unique_ptr<SyncChannel> channel_;
  Receive receive_;
  base::WeakPtrFactory<Observed> weak_{this};
};

enum class Cut {
  kBeforeCommit,
  kBeforeConfirmation,
  kAfterConfirmation,
  kBeforeGive,
  kAfterGive
};

void PauseAt(Observed& observed, Cut cut);

}  // namespace tangent::sync_test
#endif  // TANGENT_BROWSER_SYNC_SYNC_TEST_SUPPORT_H_
