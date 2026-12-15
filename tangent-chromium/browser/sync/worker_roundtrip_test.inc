// Copyright 2026 The Tangent Authors
// Included only by the standalone test target. The parent JS test handles
// device credentials and HTTP. Only synthetic wire bytes cross this boundary.
TEST_F(NigoriSyncBridgeImplTest, WorkerCiphertextRoundTrip) {
  const auto dir = base::CommandLine::ForCurrentProcess()->GetSwitchValuePath(
      "tangent-wire-dir");
  if (dir.empty()) {
    GTEST_SKIP() << "Run npm run test:crypto from sync/service";
  }
  Nigori::SetUseScryptCostParameterForTesting(false);
  std::string wire;
  ASSERT_TRUE(base::ReadFileToString(dir.AppendASCII("updates.pb"), &wire));
  sync_pb::ClientToServerResponse response;
  ASSERT_TRUE(response.ParseFromString(wire));
  ASSERT_EQ(response.client_command().set_sync_poll_interval(), 120);
  const sync_pb::SyncEntity* root = nullptr;
  const sync_pb::SyncEntity* item = nullptr;
  for (const auto& entity : response.get_updates().entries()) {
    if (entity.specifics().has_nigori()) {
      root = &entity;
    } else if (entity.specifics().has_preference()) {
      item = &entity;
    }
  }
  ASSERT_TRUE(root);
  const bool upload = !root->specifics().nigori().has_encryption_keybag();
  InitializeBridgeWithTangentPassphrase(kTangentPassphrase);
  EntityData data;
  data.specifics = root->specifics();
  ASSERT_FALSE(bridge()->MergeFullSyncData(std::move(data)).has_value());
  constexpr char kValue[] = "synthetic-private-setting-42";
  if (!upload) {
    ASSERT_TRUE(item);
    ASSERT_FALSE(bridge()->HasPendingKeysForTesting());
    sync_pb::EntitySpecifics decrypted;
    ASSERT_TRUE(cryptographer()->Decrypt(item->specifics().encrypted(),
                                         &decrypted));
    EXPECT_EQ(decrypted.preference().value(), kValue);
    ASSERT_TRUE(base::WriteFile(dir.AppendASCII("verified"), "ok"));
    return;
  }

  ASSERT_FALSE(item);
  sync_pb::ClientToServerMessage request;
  request.set_share("");
  request.set_message_contents(sync_pb::ClientToServerMessage::COMMIT);
  request.set_store_birthday(response.store_birthday());
  auto* commit = request.mutable_commit();
  commit->set_cache_guid("first-mac");
  auto* entry = commit->add_entries();
  entry->set_id_string(root->id_string());
  entry->set_version(root->version());
  *entry->mutable_specifics() = bridge()->GetDataForCommit()->specifics;
  ASSERT_TRUE(base::WriteFile(dir.AppendASCII("vault.pb"),
                              request.SerializeAsString()));
  // Simulate an ACK in the isolated bridge to produce the second fixture.
  // The driver must observe the real server ACK before sending that fixture.
  ASSERT_FALSE(bridge()->ApplyIncrementalSyncChanges(std::nullopt).has_value());
  entry->Clear();
  entry->set_name("encrypted");
  entry->set_version(0);
  entry->set_client_tag_hash("YWJj");
  sync_pb::EntitySpecifics plaintext;
  plaintext.mutable_preference()->set_name("test-setting");
  plaintext.mutable_preference()->set_value(kValue);
  entry->mutable_specifics()->mutable_preference();
  ASSERT_TRUE(cryptographer()->Encrypt(
      plaintext, entry->mutable_specifics()->mutable_encrypted()));
  ASSERT_TRUE(base::WriteFile(dir.AppendASCII("preference.pb"),
                              request.SerializeAsString()));
}
