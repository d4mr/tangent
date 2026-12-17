// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_SYNC_TEST_SUPPORT_H_
#define TANGENT_BROWSER_SYNC_SYNC_TEST_SUPPORT_H_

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
// All requests and replies pass through unchanged except in the later test.
class Observed final : public SyncChannel {
 public:
  explicit Observed(std::unique_ptr<SyncChannel> channel)
      : channel_(std::move(channel)) {}

  bool Listen(Receive receive) override {
    receive_ = std::move(receive);
    return channel_->Listen(
        base::BindRepeating(&Observed::ReplyReceived, weak_.GetWeakPtr()));
  }
  bool Active() const override { return channel_->Active(); }

  bool Send(Request request, int64_t marker, const Batch& data) override {
    if (request == Request::kCommit) {
      for (const auto& bytes : data) {
        sync_pb::SyncEntity wire;
        EXPECT_TRUE(wire.ParseFromString(bytes));
        commits.push_back(wire);
      }
      if (on_commit) {
        on_commit.Run();
      }
      if (defer) {
        defer = false;
        base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE, base::BindOnce(receive_, Reply::kCommitted,
                                      commits.back().version() + 1,
                                      Batch{commits.back().client_tag_hash()}));
        return true;
      }
    }
    if (request == Request::kUpdates) {
      ++updates;
    }
    if (pause_request == request) {
      pause_request.reset();
      paused = base::BindOnce(&Observed::Forward, weak_.GetWeakPtr(), request,
                              marker, data);
      std::move(reached).Run();
      return true;
    }
    return channel_->Send(request, marker, data);
  }

  void Forward(Request request, int64_t marker, Batch data) {
    EXPECT_TRUE(channel_->Send(request, marker, data));
  }

  void ReplyReceived(Reply reply, int64_t number, Batch data) {
    if (reply == Reply::kReady) {
      ++signals;
    }
    if (reply == Reply::kUpdates && !data.empty() && incoming) {
      std::move(incoming).Run();
    }
    if (pause_reply == reply) {
      pause_reply.reset();
      paused = base::BindOnce(receive_, reply, number, std::move(data));
      std::move(reached).Run();
      return;
    }
    receive_.Run(reply, number, std::move(data));
  }

  void Signal() { receive_.Run(Reply::kReady, 0, {}); }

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

inline void PauseAt(Observed& observed, Cut cut) {
  switch (cut) {
    case Cut::kBeforeCommit:
      observed.pause_request = SyncChannel::Request::kCommit;
      break;
    case Cut::kBeforeConfirmation:
      observed.pause_reply = SyncChannel::Reply::kCommitted;
      break;
    case Cut::kAfterConfirmation:
      observed.pause_request = SyncChannel::Request::kUpdates;
      break;
    case Cut::kBeforeGive:
      observed.pause_reply = SyncChannel::Reply::kUpdates;
      break;
    case Cut::kAfterGive:
      break;
  }
}

}  // namespace tangent::sync_test
#endif  // TANGENT_BROWSER_SYNC_SYNC_TEST_SUPPORT_H_
