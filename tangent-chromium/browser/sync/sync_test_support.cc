// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/sync_test_support.h"

namespace tangent::sync_test {

Observed::Observed(std::unique_ptr<SyncChannel> channel)
    : channel_(std::move(channel)) {}

Observed::~Observed() = default;

bool Observed::Listen(Receive receive) {
  receive_ = std::move(receive);
  return channel_->Listen(
      base::BindRepeating(&Observed::ReplyReceived, weak_.GetWeakPtr()));
}

bool Observed::Active() const {
  return channel_->Active();
}

bool Observed::Send(Request request, int64_t marker, const Batch& data) {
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

void Observed::Forward(Request request, int64_t marker, Batch data) {
  EXPECT_TRUE(channel_->Send(request, marker, data));
}

void Observed::ReplyReceived(Reply reply, int64_t number, Batch data) {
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

void PauseAt(Observed& observed, Cut cut) {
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
