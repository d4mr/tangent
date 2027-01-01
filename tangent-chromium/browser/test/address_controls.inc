// Copyright 2026 The Tangent Authors
// Included inside TangentRareStateTest.

  autofill::AddressDataManager& AddressBook() {
    return autofill::PersonalDataManagerFactory::GetForBrowserContext(
               host_->GetProfile())->address_data_manager();
  }

  void ShippingForm(bool update, bool narrow = false) {
    ASSERT_NO_FATAL_FAILURE(TestPage());
    auto* page = view_->EffectiveActiveWebContents();
    auto* data = autofill::PersonalDataManagerFactory::GetForBrowserContext(
        host_->GetProfile());
    ASSERT_TRUE(base::test::RunUntil([&] { return data->IsDataLoaded(); }));
    ASSERT_EQ(AddressBook().GetProfiles().size(), update ? 1u : 0u);
    EXPECT_FALSE(AddressBook().IsEligibleForAddressAccountStorage());
    if (narrow) {
      auto bounds = view_->GetWidget()->GetWindowBoundsInScreen();
      bounds.set_width(600);
      view_->GetWidget()->SetBounds(bounds);
      Frames();
      EXPECT_EQ(view_->GetWidget()->GetWindowBoundsInScreen().width(), 600);
    }
    const std::string street =
        narrow ? "24 " + std::string(140, 'W') + " Lane" : "24 Example Loop";
    ASSERT_NO_FATAL_FAILURE(
        SubmitShipping(page, street, update ? "5035550112" : ""));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return Find(window_, update ? @"Update address?" : @"Save address?") != nil;
    }));
    Frames(400);
    auto live = Requests::SurfacesOf(page);
    ASSERT_EQ(live.size(), 1u);
    auto* facts = std::get_if<surfaces::AddressSaveFacts>(&live.front().facts);
    ASSERT_TRUE(facts);
    EXPECT_EQ(facts->update, update);
    EXPECT_TRUE(facts->address.contains(street));
    EXPECT_TRUE(facts->address.contains("Mira Example"));
    EXPECT_EQ(facts->email, "mira@example.test");
    EXPECT_EQ(!facts->phone.empty(), update);
    ASSERT_TRUE(Appears(window_, @"Dismiss"));
    ASSERT_TRUE(Appears(window_, @"No thanks"));
    ASSERT_TRUE(Appears(window_, update ? @"Update" : @"Save"));
    EXPECT_FALSE(Find(second_, @"No thanks"));
    EXPECT_FALSE(Find(second_, @"Save address?"));
    EXPECT_FALSE(Find(second_, @"Update address?"));
    auto* controller = autofill::AddressBubblesController::FromWebContents(page);
    ASSERT_TRUE(controller && controller->GetBubbleView());
    const auto& audit = surfaces::SurfaceAudit::UnownedCountsForTesting();
    EXPECT_FALSE(audit.contains("SaveAddressProfileView"));
    EXPECT_FALSE(audit.contains("UpdateAddressProfileView"));
  }

  void NewAddress() { ShippingForm(false); }
  void LongAddress() { ShippingForm(false, true); }
  void ChangedAddress() { ShippingForm(true); }

  void AddressAnswer(NSString* label, NSString* shot, bool decided) {
    auto* page = view_->EffectiveActiveWebContents();
    auto* controller = autofill::AddressBubblesController::FromWebContents(page);
    ASSERT_TRUE(controller);
    control_test::Target target{.label = label, .shot = shot};
    if ([label isEqualToString:@"Save"] || [label isEqualToString:@"Update"]) {
      // The filled button has a drop shadow which scales with its face.
      NSRect face = [Find(window_, label) accessibilityFrame];
      target.paint = NSInsetRect(face, -2, -2);
      target.guard = NSInsetRect(face, -6, -6);
    }
    ASSERT_NO_FATAL_FAILURE(Press(target));
    EXPECT_FALSE(controller->GetBubbleView());
    EXPECT_EQ(controller->IsBubbleActive(), !decided);
    EXPECT_TRUE(Requests::SurfacesOf(page).empty());
    EXPECT_TRUE(Goes(window_, @"No thanks"));
    EXPECT_FALSE(Find(second_, @"No thanks"));
  }

  void DeclineAddress() {
    key_ = ui::VKEY_SPACE;
    ASSERT_NO_FATAL_FAILURE(AddressAnswer(@"No thanks", @"decline-address", true));
    EXPECT_TRUE(AddressBook().GetProfiles().empty());
    EXPECT_FALSE(AddressBook().IsAwaitingPendingAddressChanges());
  }

  void CloseAddress() {
    ASSERT_NO_FATAL_FAILURE(AddressAnswer(@"Dismiss", @"close-address", false));
    EXPECT_TRUE(AddressBook().GetProfiles().empty());
    if (keyboard_) {
      ASSERT_NO_FATAL_FAILURE(NewAddress());
      ASSERT_TRUE(Controls().TabTo(@"Dismiss", nil));
      Controls().Key(ui::VKEY_TAB);
      EXPECT_TRUE([Find(window_, @"No thanks") isAccessibilityFocused]);
      Controls().Key(ui::VKEY_TAB);
      EXPECT_TRUE([Find(window_, @"Save") isAccessibilityFocused]);
      Controls().Key(ui::VKEY_ESCAPE);
      Frames();
      EXPECT_TRUE(Goes(window_, @"Save address?"));
      EXPECT_TRUE(Requests::SurfacesOf(view_->EffectiveActiveWebContents()).empty());
      EXPECT_TRUE(AddressBook().GetProfiles().empty());
    }
  }

  void AcceptAddress() {
    ASSERT_NO_FATAL_FAILURE(AddressAnswer(@"Save", @"save-address", true));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return !AddressBook().IsAwaitingPendingAddressChanges() &&
             AddressBook().GetProfiles().size() == 1;
    }));
    const auto* entry = AddressBook().GetProfiles().front();
    EXPECT_EQ(entry->GetRawInfo(autofill::ADDRESS_HOME_LINE1), u"24 Example Loop");
    EXPECT_EQ(entry->GetRawInfo(autofill::EMAIL_ADDRESS), u"mira@example.test");
    EXPECT_TRUE(entry->GetRawInfo(autofill::PHONE_HOME_WHOLE_NUMBER).empty());
  }

  void AcceptAddressUpdate() {
    const auto guid = AddressBook().GetProfiles().front()->guid();
    key_ = ui::VKEY_SPACE;
    ASSERT_NO_FATAL_FAILURE(AddressAnswer(@"Update", @"update-address", true));
    ASSERT_TRUE(base::test::RunUntil([&] {
      const auto* entry = AddressBook().GetProfileByGUID(guid);
      return entry && !AddressBook().IsAwaitingPendingAddressChanges() &&
             !entry->GetRawInfo(autofill::PHONE_HOME_WHOLE_NUMBER).empty();
    }));
    ASSERT_EQ(AddressBook().GetProfiles().size(), 1u);
    auto* settings = view_->SavedDataForTesting();
    ASSERT_TRUE(settings);
    settings->Navigate("addresses");
    ASSERT_TRUE(base::test::RunUntil([&] {
      return settings->status_for_testing() == "ready" &&
             Find(window_, @"Open Mira Example");
    }));
    EXPECT_FALSE(Find(second_, @"Open Mira Example"));
    // Exercise the existing Settings editor's gateway and read back the
    // same record. Drafts from an import have no Settings row until saved.
    constexpr char kEdit[] =
        R"(/save-address/{"index":0,"contact":{"name":"Mira Example","street":"24 Example Loop","line2":"","city":"Portland","state":"OR","country":"US","postal":"97204","email":"mira@example.test","company":"","phone":"5035550112"}})";
    settings->Action(settings->token_for_testing() + kEdit);
    ASSERT_TRUE(base::test::RunUntil([&] {
      return settings->status_for_testing() != "saving";
    }));
    ASSERT_EQ(settings->status_for_testing(), "ready");
    const auto* edited = AddressBook().GetProfileByGUID(guid);
    ASSERT_TRUE(edited);
    EXPECT_EQ(edited->GetRawInfo(autofill::ADDRESS_HOME_ZIP), u"97204");
    settings->Deactivate();
    // The PRE_ process and keyboard process share the test profile.
    AddressBook().RemoveProfile(guid);
    ASSERT_TRUE(base::test::RunUntil([&] {
      return !AddressBook().IsAwaitingPendingAddressChanges() &&
             AddressBook().GetProfiles().empty();
    }));
  }
