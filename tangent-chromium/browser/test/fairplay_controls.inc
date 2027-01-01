// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// TangentRareStateTest journeys with a live key-system refusal.
  void FairPlayPeek() {
    ASSERT_NO_FATAL_FAILURE(AttachPeek(&media_peek_));
    if (GetParam().light) {
      base::test::TestFuture<Status> changed;
      service_->SetSpaceTheme(service_->CommittedSpaceId(view_->viewport_id()),
                              {"#b2bef5"}, 0, 1, 0, changed.GetCallback());
      ASSERT_EQ(changed.Get(), Status::kOk);
    }
    ASSERT_TRUE(embedded_https_test_server().Start());
    auto* page = media_peek_.peek.get();
    ASSERT_TRUE(content::NavigateToURL(
        page, embedded_https_test_server().GetURL("/title2.html")));
    ASSERT_NO_FATAL_FAILURE(media_test::Refuse(page->GetPrimaryMainFrame()));
    crash_scope_ = @"This video needs Apple FairPlay";
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(window_, crash_scope_) != nil; }));
    Frames(550);
    ASSERT_TRUE(media_test::Notice(page));
    EXPECT_FALSE(media_test::Notice(media_peek_.anchor));
    EXPECT_TRUE(Goes(window_, @"Play with WebKit"));
    EXPECT_FALSE(Find(second_, crash_scope_));
  }

  void ClosePeekNotice() {
    key_ = GetParam().light ? ui::VKEY_SPACE : ui::VKEY_RETURN;
    ASSERT_NO_FATAL_FAILURE(Press({.label = @"Dismiss",
                                   .shot = @"close-peek-notice",
                                   .ends_on_down = true}));
    EXPECT_FALSE(media_test::Notice(media_peek_.peek));
    EXPECT_TRUE(Goes(window_, crash_scope_));
    EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()), media_peek_.anchor);
    DismissPeek(media_peek_);
    media_peek_ = {};
  }
  AttachedPeek media_peek_;

  void FairPlayPage(bool secure, bool narrow = false) {
    if (narrow) {
      auto bounds = view_->GetWidget()->GetWindowBoundsInScreen();
      bounds.set_width(view_->GetMinimumSize().width());
      view_->GetWidget()->SetBounds(bounds);
      Frames();
    }
    auto* page = view_->EffectiveActiveWebContents();
    ASSERT_TRUE(page);
    if (secure) {
      webkit::TangentWebKitSurface::SetTrustLoopbackCertsForTesting(true);
      if (!embedded_https_test_server().Started())
        ASSERT_TRUE(embedded_https_test_server().Start());
      ASSERT_TRUE(content::NavigateToURL(
          page, embedded_https_test_server().GetURL("/title2.html")));
    } else {
      ASSERT_NO_FATAL_FAILURE(TestPage());
    }
    ASSERT_FALSE(TangentContentEngine::IsOriginRemembered(page));
    ASSERT_NO_FATAL_FAILURE(media_test::Refuse(page->GetPrimaryMainFrame()));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return media_test::Notice(page).has_value(); }));
    Frames(550);
    crash_scope_ = @"This video needs Apple FairPlay";
    id card = control_test::Await(window_, crash_scope_);
    ASSERT_TRUE(card);
    ASSERT_TRUE(Appears(card, @"Dismiss"));
    EXPECT_TRUE((secure ? Appears : Goes)(card, @"Play with WebKit"));
    const auto notice = media_test::Notice(page);
    ASSERT_TRUE(notice);
    const auto& facts = std::get<surfaces::InfoBarFacts>(notice->facts);
    const bool offers_site = secure && !page->GetBrowserContext()->IsOffTheRecord();
    EXPECT_EQ(facts.link_text.empty(), !offers_site);
    if (offers_site) {
      site_ = base::SysUTF8ToNSString(facts.link_text);
      EXPECT_TRUE(Appears(card, site_));
    }
    EXPECT_FALSE(Find(second_, crash_scope_));
  }
  void FairPlay() { FairPlayPage(true); }
  void NarrowFairPlay() { FairPlayPage(true, true); }
  void InsecureFairPlay() { FairPlayPage(false); }

  void SwitchPlayer(bool remember) {
    auto* page = view_->EffectiveActiveWebContents();
    const auto url = page->GetLastCommittedURL();
    const auto uuid = *TangentTabId::Get(page);
    auto* other = other_->EffectiveActiveWebContents();
    key_ = GetParam().light ? ui::VKEY_SPACE : ui::VKEY_RETURN;
    if (remember) {
      ASSERT_NO_FATAL_FAILURE(Press({.label = site_,
                                     .shot = @"always",
                                     .feedback = Feedback::kUnderline,
                                     .cursor = NSCursor.pointingHandCursor,
                                     .ends_on_down = true}));
    } else {
      ASSERT_NO_FATAL_FAILURE(Press({.label = @"Play with WebKit",
                                     .shot = @"play-webkit",
                                     .ends_on_down = true}));
    }
    for (int attempt = 0; attempt < (remember ? 2 : 1); ++attempt) {
      ASSERT_TRUE(base::test::RunUntil([&] {
        auto* current = view_->EffectiveActiveWebContents();
        auto* engine = TangentContentEngine::ForCarrier(current);
        if (!engine || !engine->surface())
          return false;
        const auto& facts = engine->surface()->facts();
        return facts.url == url && !facts.loading &&
               facts.title == u"Title Of Awesomeness";
      }));
      auto* carrier = view_->EffectiveActiveWebContents();
      EXPECT_EQ(*TangentTabId::Get(carrier), uuid);
      EXPECT_EQ(remember, TangentContentEngine::IsOriginRemembered(carrier));
      EXPECT_FALSE(media_test::Notice(carrier));
      EXPECT_TRUE(Goes(window_, crash_scope_));
      EXPECT_FALSE(Find(second_, crash_scope_));
      EXPECT_EQ(other_->EffectiveActiveWebContents(), other);
      if (attempt)
        break;
      ASSERT_TRUE(TangentContentEngine::RequestChromium(carrier));
      ASSERT_TRUE(base::test::RunUntil(
          [&] { return !TangentContentEngine::IsCarrier(carrier); }));
      ASSERT_TRUE(content::WaitForLoadStop(carrier));
      ASSERT_NO_FATAL_FAILURE(media_test::Refuse(carrier->GetPrimaryMainFrame()));
      if (!remember) {
        ASSERT_TRUE(base::test::RunUntil(
            [&] { return media_test::Notice(carrier).has_value(); }));
        EXPECT_FALSE(TangentContentEngine::IsCarrier(carrier));
      }
    }
  }
  void PlayWebKit() { SwitchPlayer(false); }
  void AlwaysWebKit() { SwitchPlayer(true); }

  void CloseFairPlay() {
    auto* page = view_->EffectiveActiveWebContents();
    if (keyboard_ && !TangentContentEngine::CanOfferWebKit(page)) {
      ASSERT_TRUE(Controls().TabTo(@"Dismiss", nil));
      Controls().Key(ui::VKEY_ESCAPE);
      Frames();
    } else {
      key_ = GetParam().light ? ui::VKEY_SPACE : ui::VKEY_RETURN;
      ASSERT_NO_FATAL_FAILURE(Press({.label = @"Dismiss",
                                     .shot = @"close-webkit",
                                     .ends_on_down = true}));
    }
    EXPECT_TRUE(Goes(window_, crash_scope_));
    EXPECT_FALSE(media_test::Notice(page));
    ASSERT_TRUE(content::NavigateToURL(page, page->GetLastCommittedURL().Resolve("/title1.html")));
    ASSERT_NO_FATAL_FAILURE(media_test::Refuse(page->GetPrimaryMainFrame()));
    Frames(surfaces::kProtectedMediaNoticeDelay.InMilliseconds() + 250);
    EXPECT_FALSE(media_test::Notice(page));
    EXPECT_FALSE(TangentContentEngine::IsCarrier(page));
    EXPECT_FALSE(TangentContentEngine::IsOriginRemembered(page));
    EXPECT_FALSE(Find(second_, crash_scope_));

    // A page's own reload leaves the notice closed. The user's brings it back.
    for (bool user : {false, true}) {
      content::TestNavigationObserver reload(page);
      if (user)
        ASSERT_TRUE(chrome::ExecuteCommand(view_->browser(), IDC_RELOAD));
      else
        ASSERT_TRUE(content::ExecJs(page, "setTimeout(() => location.reload())"));
      reload.Wait();
      ASSERT_TRUE(reload.last_navigation_succeeded());
      ASSERT_NO_FATAL_FAILURE(media_test::Refuse(page->GetPrimaryMainFrame()));
      Frames(surfaces::kProtectedMediaNoticeDelay.InMilliseconds() + 250);
      EXPECT_EQ(user, media_test::Notice(page).has_value());
      EXPECT_TRUE((user ? Appears : Goes)(window_, crash_scope_));
      EXPECT_FALSE(Find(second_, crash_scope_));
    }
  }
  NSString* site_ = nil;
