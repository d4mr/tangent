// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_content_chips.h"

#include <memory>
#include <string>
#include <utility>

#include "base/functional/bind.h"
#include "base/location.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/strings/strcat.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "chrome/browser/ui/chrome_pages.h"
#include "chrome/browser/ui/content_settings/content_setting_bubble_model.h"
#include "chrome/browser/ui/content_settings/content_setting_bubble_model_delegate.h"
#include "chrome/browser/ui/content_settings/content_setting_image_model.h"
#include "chrome/browser/ui/webui/settings/site_settings_helper.h"
#include "chrome/common/webui_url_constants.h"
#include "chrome/grit/generated_resources.h"
#include "components/content_settings/core/common/content_settings_types.h"
#include "components/strings/grit/components_strings.h"
#include "content/public/browser/page.h"
#include "content/public/browser/visibility.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "ui/base/l10n/l10n_util.h"
#include "ui/base/page_transition_types.h"
#include "ui/base/window_open_disposition.h"
#include "ui/events/event.h"
#include "ui/gfx/geometry/point_f.h"
#include "url/gurl.h"

namespace tangent::surfaces {

namespace {

using BubbleContent = ContentSettingBubbleModel::BubbleContent;
using ImageType = ContentSettingImageModel::ImageType;
using ManageTextStyle = ContentSettingBubbleModel::ManageTextStyle;

// Opens settings as a new tab of the tab the chip belongs to, through the
// tab's own OpenURL (Tangent's tab placement), never through a Browser.
class ChipSettingsOpener : public ContentSettingBubbleModelDelegate {
 public:
  explicit ChipSettingsOpener(content::WebContents* contents)
      : contents_(contents) {}

  // ContentSettingBubbleModelDelegate:
  // No owned chip offers these two.
  void ShowCollectedCookiesDialog(content::WebContents*) override {}
  void ShowLearnMorePage(ContentSettingsType) override {}
  void ShowContentSettingsPage(ContentSettingsType type) override {
    // chrome::ShowContentSettingsExceptions's page for `type`.
    Open(base::StrCat({chrome::kContentSettingsSubPage, "/",
                       site_settings::ContentSettingsTypeToGroupName(type)}));
  }
  void ShowMediaSettingsPage() override {
    // chrome::ShowContentSettings(MEDIASTREAM_MIC)'s page.
    Open(base::StrCat({chrome::kContentSettingsSubPage, "#",
                       site_settings::ContentSettingsTypeToGroupName(
                           ContentSettingsType::MEDIASTREAM_MIC)}));
  }

 private:
  void Open(std::string_view sub_page) {
    contents_->OpenURL(
        content::OpenURLParams(chrome::GetSettingsUrl(sub_page),
                               content::Referrer(),
                               WindowOpenDisposition::NEW_FOREGROUND_TAB,
                               ui::PAGE_TRANSITION_LINK,
                               /*is_renderer_initiated=*/false),
        /*navigation_handle_callback=*/{});
  }

  const raw_ptr<content::WebContents> contents_;
};

// The stock bubble's manage control: shown as a button or a hover row, not
// at all for kNone, and as a checkbox (no owned chip has one) never here.
std::u16string ManageLabel(const BubbleContent& content) {
  return content.manage_text_style == ManageTextStyle::kButton ||
                 content.manage_text_style == ManageTextStyle::kHoverButton
             ? content.manage_text
             : std::u16string();
}

// The stock bubble's Done button (ContentSettingBubbleContents): none beside
// a hover-row manage control, "Got it" under policy, else the model's text
// or "Done".
std::u16string DoneLabel(const BubbleContent& content) {
  if (content.manage_text_style == ManageTextStyle::kHoverButton) {
    return std::u16string();
  }
  if (!content.is_user_modifiable) {
    return l10n_util::GetStringUTF16(IDS_SETTINGS_GOT_IT);
  }
  return content.done_button_text.empty()
             ? l10n_util::GetStringUTF16(IDS_DONE)
             : content.done_button_text;
}

// The bubble's allow / keep-blocking radio, when it has one the user can
// change.
bool HasChoice(const BubbleContent& content) {
  return content.radio_group.radio_items.size() == 2;
}

// One chip: Chromium's image model for its type and, while the chip is open,
// the bubble model behind it, with the stock bubble's lifetime: built when
// the chip opens (or Chromium auto-opens it), its radio committed when it
// closes, dropped uncommitted when its page goes.
class ContentChip : public SurfaceClient,
                    public ContentSettingBubbleModel::Owner {
 public:
  ContentChip(content::WebContents* contents, ImageType type)
      : contents_(contents),
        opener_(contents),
        image_(ContentSettingImageModel::CreateForContentType(type)) {}

  ContentChip(const ContentChip&) = delete;
  ContentChip& operator=(const ContentChip&) = delete;
  ~ContentChip() override = default;

  // Re-reads Chromium's state. Runs posted, never inside the notification
  // that asked for it: the pop-up blocker refreshes the location bar before
  // it tells list observers about the pop-up it just added, so a bubble
  // built inside that refresh would list it twice.
  void Refresh() {
    image_->Update(contents_);
    // The bubble belongs to the page it was opened on (its radio names that
    // page's site). A new primary page drops it uncommitted, as the stock
    // bubble's model is reset when its page goes.
    if (bubble_ && page_.get() != &contents_->GetPrimaryPage()) {
      bubble_.reset();
    }
    if (!image_->is_visible()) {
      // The chip goes, and an open bubble closes with it.
      Close();
      surface_ = ScopedSurface();
      return;
    }
    if (!bubble_ && image_->ShouldAutoOpenBubble(contents_)) {
      Open();
      image_->SetBubbleWasAutoOpened(contents_);
    }
    Publish();
  }

  // The tab went out of sight: the stock bubble closes (and commits), and
  // as its widget's Close does, after the current task: the tab is hidden
  // from inside the bubble model's own calls (choosing a pop-up opens it in
  // front), which must not outlive their model.
  void Hide() {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(
                       [](base::WeakPtr<ContentChip> chip) {
                         if (chip) {
                           chip->Close();
                           chip->Publish();
                         }
                       },
                       weak_factory_.GetWeakPtr()));
  }

  // Lets go of Chromium's models while the tab's other helpers still exist,
  // uncommitted, as the stock bubble's model is reset with its WebContents.
  void Drop() {
    surface_ = ScopedSurface();
    bubble_.reset();
  }

  // ContentSettingBubbleModel::Owner:
  void OnListItemAdded(const ContentSettingBubbleModel::ListItem&) override {
    Publish();
  }
  // The model tells its owner before it erases the item; publish once it
  // has.
  void OnListItemRemovedAt(int) override {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&ContentChip::Publish, weak_factory_.GetWeakPtr()));
  }
  int GetSelectedRadioOption() override { return selected_; }
  // Only the quiet-permission bubble asks to be closed; no chip here is one.
  void CloseBubble() override {}

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    if (!surface_.is_registered()) {
      return false;
    }
    if (!bubble_) {
      // A closed chip only opens.
      if (answer.action != SurfaceAction::kOpen) {
        return false;
      }
      Open();
      Publish();
      return true;
    }
    const BubbleContent& content = bubble_->bubble_content();
    switch (answer.action) {
      case SurfaceAction::kChoose: {
        if (answer.choices.size() != 1) {
          return false;
        }
        for (size_t i = 0; i < content.list_items.size(); ++i) {
          if (KeyOf(content.list_items[i]) == answer.choices[0]) {
            // As a plain click on the stock bubble's entry: the pop-up opens
            // as the page asked for it, and the bubble stays.
            bubble_->OnListItemClicked(
                static_cast<int>(i),
                ui::MouseEvent(ui::EventType::kMousePressed, gfx::PointF(),
                               gfx::PointF(), base::TimeTicks::Now(),
                               /*flags=*/0, /*changed_button_flags=*/0));
            return true;
          }
        }
        return false;
      }
      case SurfaceAction::kAllow:
      case SurfaceAction::kDeny:
        if (!HasChoice(content) || !content.is_user_modifiable) {
          return false;
        }
        // Selects a radio, as the stock bubble does; the selection commits
        // when the chip closes.
        selected_ = answer.action == SurfaceAction::kAllow
                        ? ContentSettingBubbleModel::kAllowButtonIndex
                        : 1 - ContentSettingBubbleModel::kAllowButtonIndex;
        Publish();
        return true;
      case SurfaceAction::kOpenSettings: {
        if (ManageLabel(content).empty()) {
          return false;
        }
        // As the stock manage control: the bubble closes, then manages.
        std::unique_ptr<ContentSettingBubbleModel> bubble = std::move(bubble_);
        bubble->CommitChanges();
        bubble->OnManageButtonClicked();
        Publish();
        return true;
      }
      case SurfaceAction::kDone:
        if (DoneLabel(content).empty()) {
          return false;
        }
        // As the stock Done button: the model's own Done, then the close.
        bubble_->OnDoneButtonClicked();
        Close();
        Publish();
        return true;
      case SurfaceAction::kClose:
        Close();
        Publish();
        return true;
      default:
        return false;
    }
  }

 private:
  // A list item's key: its Chromium id, shifted so that 0 stays "cannot be
  // chosen".
  static uint64_t KeyOf(const ContentSettingBubbleModel::ListItem& item) {
    return static_cast<uint64_t>(item.item_id) + 1;
  }

  // The stock icon's click.
  void Open() {
    bubble_ = image_->CreateBubbleModel(&opener_, contents_);
    bubble_->set_owner(this);
    page_ = contents_->GetPrimaryPage().GetWeakPtr();
    selected_ = bubble_->bubble_content().radio_group.default_item;
  }

  // The stock bubble's close (Done, Escape, a click away, the tab hidden):
  // the radio selection commits, and the model goes.
  void Close() {
    if (!bubble_) {
      return;
    }
    std::unique_ptr<ContentSettingBubbleModel> bubble = std::move(bubble_);
    bubble->CommitChanges();
  }

  ContentChipFacts Facts() const {
    ContentChipFacts facts;
    facts.blocked = image_->is_blocked();
    facts.tooltip = base::UTF16ToUTF8(image_->get_tooltip());
    if (!bubble_) {
      return facts;
    }
    const BubbleContent& content = bubble_->bubble_content();
    facts.open = true;
    facts.title = base::UTF16ToUTF8(content.title);
    facts.message = base::UTF16ToUTF8(content.message);
    for (const ContentSettingBubbleModel::ListItem& item :
         content.list_items) {
      facts.entries.push_back(
          {.key = KeyOf(item),
           .title = item.title.empty() ? item.url.spec()
                                       : base::UTF16ToUTF8(item.title)});
    }
    if (HasChoice(content)) {
      const int allow = ContentSettingBubbleModel::kAllowButtonIndex;
      facts.allow_label =
          base::UTF16ToUTF8(content.radio_group.radio_items[allow]);
      facts.block_label =
          base::UTF16ToUTF8(content.radio_group.radio_items[1 - allow]);
      facts.allowed = content.radio_group.default_item == allow;
      facts.allow_selected = selected_ == allow;
      facts.modifiable = content.is_user_modifiable;
    }
    facts.manage_label = base::UTF16ToUTF8(ManageLabel(content));
    facts.done_label = base::UTF16ToUTF8(DoneLabel(content));
    return facts;
  }

  void Publish() {
    if (!image_->is_visible()) {
      return;
    }
    if (surface_.is_registered()) {
      surface_.Update(Facts());
    } else {
      surface_ = TangentTabSurfaces::Register(contents_, this, Facts());
    }
  }

  const raw_ptr<content::WebContents> contents_;
  ChipSettingsOpener opener_;
  std::unique_ptr<ContentSettingImageModel> image_;
  std::unique_ptr<ContentSettingBubbleModel> bubble_;
  base::WeakPtr<content::Page> page_;
  int selected_ = 0;
  ScopedSurface surface_;
  base::WeakPtrFactory<ContentChip> weak_factory_{this};
};

// The tab's owned chips.
class ContentChips : public content::WebContentsUserData<ContentChips>,
                     public content::WebContentsObserver {
 public:
  ContentChips(const ContentChips&) = delete;
  ContentChips& operator=(const ContentChips&) = delete;
  ~ContentChips() override = default;

  void ScheduleRefresh() {
    if (refresh_pending_) {
      return;
    }
    refresh_pending_ = true;
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&ContentChips::Refresh,
                                  weak_factory_.GetWeakPtr()));
  }

 private:
  friend class content::WebContentsUserData<ContentChips>;

  explicit ContentChips(content::WebContents* contents)
      : content::WebContentsUserData<ContentChips>(*contents),
        content::WebContentsObserver(contents),
        popups_(contents, ImageType::kPopups) {}

  // content::WebContentsObserver:
  // A bubble model observes other tab helpers (the pop-up blocker's list),
  // and the tab's user data is destroyed in no set order: drop the models
  // first.
  void WebContentsDestroyed() override { popups_.Drop(); }
  // The stock location bar re-reads its icons for a new page; so does the
  // chip (the new page's settings say whether it still shows).
  void PrimaryPageChanged(content::Page&) override { ScheduleRefresh(); }
  // The stock bubble closes when its tab is hidden.
  void OnVisibilityChanged(content::Visibility visibility) override {
    if (visibility == content::Visibility::HIDDEN) {
      popups_.Hide();
    }
  }

  void Refresh() {
    refresh_pending_ = false;
    if (!web_contents()) {
      return;
    }
    popups_.Refresh();
  }

  ContentChip popups_;
  bool refresh_pending_ = false;
  base::WeakPtrFactory<ContentChips> weak_factory_{this};

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(ContentChips);

}  // namespace

void UpdateContentChips(content::WebContents* contents) {
  if (!contents) {
    return;
  }
  ContentChips::CreateForWebContents(contents);
  ContentChips::FromWebContents(contents)->ScheduleRefresh();
}

}  // namespace tangent::surfaces
