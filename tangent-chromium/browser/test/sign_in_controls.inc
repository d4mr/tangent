// Copyright 2026 The Tangent Authors
// Included inside TangentRareStateTest.

  using FedCm = content::IdentityRequestDialogController;
  static constexpr auto kSignInMode = blink::mojom::RpMode::kActive;
  static constexpr auto kSignInContext = blink::mojom::RpContext::kSignIn;

  // Everything the card answers, as Chromium's request would hear it.
  std::unique_ptr<IdentityDialogController> sign_in_;
  std::vector<std::string> sign_in_accounts_;
  int sign_in_logins_ = 0, sign_in_details_ = 0, sign_in_closed_ = 0;
  FedCm::DismissReason sign_in_reason_ = FedCm::DismissReason::kOther;

  FedCm::DismissCallback SignInClosed() {
    return base::BindLambdaForTesting([&](FedCm::DismissReason reason) {
      ++sign_in_closed_;
      sign_in_reason_ = reason;
    });
  }
  FedCm::LoginToIdPCallback SignInElsewhere() {
    return base::BindLambdaForTesting([&](const GURL& config, GURL login) {
      EXPECT_EQ(config, GURL("https://idp.test/config"));
      EXPECT_EQ(login, GURL("https://idp.test/login"));
      ++sign_in_logins_;
    });
  }
  static content::IdentityProviderMetadata Provider() {
    content::IdentityProviderMetadata provider;
    provider.config_url = GURL("https://idp.test/config");
    provider.idp_login_url = GURL("https://idp.test/login");
    return provider;
  }
  static content::RelyingPartyData Site() { return {u"shop.test", u""}; }

  // A page asks with the controller Chromium uses.
  void AskToSignIn() {
    sign_in_.reset();
    ASSERT_NO_FATAL_FAILURE(TestPage());
    sign_in_accounts_.clear();
    sign_in_logins_ = sign_in_details_ = sign_in_closed_ = 0;
    sign_in_ = std::make_unique<IdentityDialogController>(
        view_->EffectiveActiveWebContents());
  }
  surfaces::FedCmFacts SignInFacts() {
    auto live = Requests::SurfacesOf(view_->EffectiveActiveWebContents());
    EXPECT_EQ(live.size(), 1u);
    auto* facts = live.empty()
                      ? nullptr
                      : std::get_if<surfaces::FedCmFacts>(&live.front().facts);
    EXPECT_TRUE(facts);
    return facts ? *facts : surfaces::FedCmFacts();
  }
  // In this window only, and past the moment in which it takes no answer.
  void SignInShows(surfaces::FedCmFacts::State state, NSString* label) {
    ASSERT_TRUE(
        base::test::RunUntil([&] { return Find(window_, label) != nil; }));
    Frames(650);
    EXPECT_EQ(SignInFacts().state, state);
    EXPECT_TRUE(Find(window_, @"Dismiss"));
    EXPECT_FALSE(Find(second_, label));
    EXPECT_FALSE(surfaces::SurfaceAudit::UnownedCountsForTesting().contains(
        "AccountSelectionBubbleView"));
  }
  void SignInGone() {
    EXPECT_TRUE(
        Requests::SurfacesOf(view_->EffectiveActiveWebContents()).empty());
    EXPECT_FALSE(Find(window_, @"Sign in to shop.test"));
    EXPECT_FALSE(Find(window_, @"Dismiss"));
  }

  static constexpr NSString* kKnownAccount =
      @"Ada Lovelace, ada.lovelace@example.test";
  static constexpr NSString* kNewAccount =
      @"Ada at Work, ada@analytical.test";

  void ShowSignIn(bool several, bool narrow = false) {
    ASSERT_NO_FATAL_FAILURE(AskToSignIn());
    if (narrow) {
      auto bounds = view_->GetWidget()->GetWindowBoundsInScreen();
      bounds.set_width(600);
      view_->GetWidget()->SetBounds(bounds);
      Frames();
    }
    auto provider = base::MakeRefCounted<content::IdentityProviderData>(
        "idp.test", Provider(),
        content::ClientMetadata(
            embedded_test_server()->GetURL("/title2.html"),
            embedded_test_server()->GetURL("/title1.html"), GURL(),
            gfx::Image()),
        kSignInContext, std::nullopt,
        std::vector<content::IdentityRequestDialogDisclosureField>(), false);
    auto account = [&](std::string id, std::string address, std::string name,
                       std::optional<base::Time> used) {
      auto made = base::MakeRefCounted<content::IdentityRequestAccount>(
          id, address, name, address, name, "Ada", GURL(), "", "",
          std::vector<std::string>(), std::vector<std::string>(),
          std::vector<std::string>(), std::vector<std::string>(), std::nullopt,
          content::IdentityRequestAccount::LoginState::kSignUp, used);
      made->identity_provider = provider;
      return made;
    };
    auto known = account("known",
                         narrow ? std::string(80, 'a') + "@example.test"
                                : "ada.lovelace@example.test",
                         "Ada Lovelace", base::Time::Now());
    std::vector accounts = {known};
    if (several) {
      auto fresh =
          account("new", "ada@analytical.test", "Ada at Work", std::nullopt);
      using Field = content::IdentityRequestDialogDisclosureField;
      fresh->fields = {Field::kName, Field::kEmail, Field::kPicture};
      accounts.push_back(fresh);
    }
    ASSERT_TRUE(sign_in_->ShowAccountsDialog(
        Site(), {provider}, accounts, {}, kSignInMode,
        base::BindLambdaForTesting(
            [&](const GURL& config, const std::string& id, bool) {
              EXPECT_EQ(config, GURL("https://idp.test/config"));
              sign_in_accounts_.push_back(id);
            }),
        SignInElsewhere(), SignInClosed(), base::DoNothing()));
    ASSERT_NO_FATAL_FAILURE(
        SignInShows(several ? surfaces::FedCmFacts::State::kChoose
                            : surfaces::FedCmFacts::State::kConfirm,
                    @"Sign in to shop.test"));
  }
  void SeveralAccounts() { ShowSignIn(true); }
  void KnownAccount() { ShowSignIn(false); }
  void NarrowSignIn() { ShowSignIn(false, true); }

  void SignInFilled(NSString* label, NSString* shot) {
    // The filled button has a drop shadow which scales with its face. The
    // quiet answer close under it may still be losing the pointer.
    NSRect face = [Find(window_, label) accessibilityFrame];
    ASSERT_FALSE(NSIsEmptyRect(face));
    id quiet = Find(window_, @"Use another account");
    ASSERT_NO_FATAL_FAILURE(Press({.label = label,
                                   .shot = shot,
                                   .paint = NSInsetRect(face, -2, -2),
                                   .guard = NSInsetRect(face, -6, -6),
                                   .moving_sibling =
                                       quiet ? [quiet accessibilityFrame]
                                             : NSZeroRect}));
  }

  void PickNewAccount() {
    ASSERT_TRUE(Find(window_, kKnownAccount));
    ASSERT_NO_FATAL_FAILURE(
        Press({.label = kNewAccount, .shot = @"sign-in-account"}));
    // What the site gets comes before the answer.
    EXPECT_TRUE(sign_in_accounts_.empty());
    ASSERT_NO_FATAL_FAILURE(SignInShows(
        surfaces::FedCmFacts::State::kConfirm, @"Continue as Ada"));
    EXPECT_EQ(SignInFacts().shares.size(), 3u);
    EXPECT_FALSE(Find(window_, kKnownAccount));
  }

  void ReadTerm(NSString* label, const char* path) {
    auto* page = view_->EffectiveActiveWebContents();
    const auto tab = TangentTabId::GetOrCreate(page).AsLowercaseString();
    const int count = host_->tab_strip_model()->count();
    NSRect link = [Find(window_, label) accessibilityFrame];
    ASSERT_FALSE(NSIsEmptyRect(link));
    ASSERT_NO_FATAL_FAILURE(Press({.label = label,
                                   .shot = @"sign-in-term",
                                   .feedback = Feedback::kUnderline,
                                   .paint = link,
                                   .cursor = NSCursor.pointingHandCursor}));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return view_->EffectiveActiveWebContents() != page; }));
    auto* opened = view_->EffectiveActiveWebContents();
    ASSERT_TRUE(opened);
    EXPECT_EQ(host_->tab_strip_model()->count(), count + 1);
    EXPECT_EQ(opened->GetVisibleURL(), embedded_test_server()->GetURL(path));
    ASSERT_TRUE(content::WaitForLoadStop(opened));
    Frames();
    // The question belongs to its page and is still there.
    EXPECT_FALSE(Find(window_, @"Continue as Ada"));
    EXPECT_EQ(sign_in_closed_, 0);
    ASSERT_NO_FATAL_FAILURE(SelectTab(tab));
    ASSERT_NO_FATAL_FAILURE(SignInShows(
        surfaces::FedCmFacts::State::kConfirm, @"Continue as Ada"));
  }
  void ReadPrivacy() { ReadTerm(@"Privacy policy", "/title1.html"); }
  void ReadTerms() { ReadTerm(@"Terms", "/title2.html"); }

  void BackToAccounts() {
    ASSERT_NO_FATAL_FAILURE(
        Press({@"Use another account", @"sign-in-another"}));
    ASSERT_NO_FATAL_FAILURE(
        SignInShows(surfaces::FedCmFacts::State::kChoose, kKnownAccount));
    EXPECT_EQ(sign_in_logins_, 0);
    EXPECT_EQ(sign_in_closed_, 0);
  }
  void UseAnotherAccount() {
    ASSERT_NO_FATAL_FAILURE(
        Press({@"Use another account", @"sign-in-another"}));
    EXPECT_EQ(sign_in_logins_, 1);
    EXPECT_EQ(sign_in_closed_, 0);
    EXPECT_TRUE(sign_in_accounts_.empty());
  }
  void AgreeToSignIn() {
    const std::string expected = SignInFacts().shares.empty() ? "known" : "new";
    key_ = ui::VKEY_SPACE;
    ASSERT_NO_FATAL_FAILURE(
        SignInFilled(@"Continue as Ada", @"sign-in-continue"));
    EXPECT_EQ(sign_in_accounts_, std::vector<std::string>{expected});
    ASSERT_NO_FATAL_FAILURE(SignInShows(
        surfaces::FedCmFacts::State::kVerifying, @"Signing in to shop.test…"));
    EXPECT_FALSE(Find(window_, @"Continue as Ada"));
  }

  void CloseSignIn() {
    ASSERT_NO_FATAL_FAILURE(
        Press({.label = @"Dismiss",
               .shot = @"close-sign-in",
               .ends_on_down = true}));
    EXPECT_EQ(sign_in_closed_, 1);
    EXPECT_EQ(sign_in_reason_, FedCm::DismissReason::kCloseButton);
    SignInGone();
    if (keyboard_) {
      ASSERT_NO_FATAL_FAILURE(KnownAccount());
      ASSERT_TRUE(Controls().TabTo(@"Continue as Ada", nil));
      Controls().Key(ui::VKEY_ESCAPE);
      Frames();
      EXPECT_EQ(sign_in_closed_, 1);
      EXPECT_TRUE(sign_in_accounts_.empty());
      SignInGone();
    }
  }

  void Connecting() {
    ASSERT_NO_FATAL_FAILURE(AskToSignIn());
    ASSERT_TRUE(sign_in_->ShowLoadingDialog(Site(), "idp.test", kSignInContext,
                                            kSignInMode, SignInClosed()));
    ASSERT_NO_FATAL_FAILURE(
        SignInShows(surfaces::FedCmFacts::State::kConnecting,
                    @"Signing in to shop.test…"));
  }
  void SignedOutOfProvider() {
    ASSERT_NO_FATAL_FAILURE(AskToSignIn());
    ASSERT_TRUE(sign_in_->ShowFailureDialog(
        Site(), "idp.test", kSignInContext, kSignInMode, Provider(), {},
        SignInClosed(), SignInElsewhere()));
    ASSERT_NO_FATAL_FAILURE(SignInShows(
        surfaces::FedCmFacts::State::kSignedOut, @"Sign in to idp.test"));
  }
  void SignInAtProvider() {
    ASSERT_NO_FATAL_FAILURE(
        SignInFilled(@"Sign in to idp.test", @"sign-in-login"));
    EXPECT_EQ(sign_in_logins_, 1);
    EXPECT_EQ(sign_in_closed_, 0);
  }

  void FailSignIn() {
    ASSERT_NO_FATAL_FAILURE(AskToSignIn());
    ASSERT_TRUE(sign_in_->ShowErrorDialog(
        Site(), "idp.test", kSignInContext, kSignInMode, Provider(),
        content::IdentityCredentialTokenError{"server_error",
                                              GURL("https://idp.test/error")},
        SignInClosed(),
        base::BindLambdaForTesting([&] { ++sign_in_details_; })));
    ASSERT_NO_FATAL_FAILURE(SignInShows(surfaces::FedCmFacts::State::kFailed,
                                        @"idp.test couldn’t sign you in"));
    EXPECT_FALSE(Find(window_, @"server_error"));
  }
  void FailureDetails() {
    ASSERT_NO_FATAL_FAILURE(Press({@"More details", @"sign-in-details"}));
    EXPECT_EQ(sign_in_details_, 1);
    EXPECT_EQ(sign_in_closed_, 1);
    EXPECT_EQ(sign_in_reason_, FedCm::DismissReason::kMoreDetailsButton);
    SignInGone();
  }
  void AcceptFailure() {
    ASSERT_NO_FATAL_FAILURE(Press({@"Close", @"sign-in-close"}));
    EXPECT_EQ(sign_in_details_, 0);
    EXPECT_EQ(sign_in_closed_, 1);
    EXPECT_EQ(sign_in_reason_, FedCm::DismissReason::kGotItButton);
    SignInGone();
  }
