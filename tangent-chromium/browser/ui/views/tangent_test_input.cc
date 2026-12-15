// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_test_input.h"

#if !defined(OFFICIAL_BUILD)

#include "base/functional/bind.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"

namespace tangent {

TangentTestInput::TangentTestInput(TangentBrowserView& view,
                                   const base::FilePath& dir)
    : view_(view),
      input_path_(dir.Append("tangent-test-input.txt")),
      state_path_(dir.Append("tangent-test-state.json")) {}

TangentTestInput::~TangentTestInput() = default;

void TangentTestInput::Start() {
  timer_.Start(FROM_HERE, base::Milliseconds(50), this,
               &TangentTestInput::PollTestInput);
}

void TangentTestInput::PollTestInput() {
  // Command file: one op per line, coordinates in view-local (= window)
  // logical px. Core ops include "down x y" / "drag x y" / "up x y" /
  // "move x y", plus aimed semantic probes documented below.
  // Only the ACTIVE (key) window consumes the file, so scripts target the
  // frontmost window. The file is truncated after reading.
  // First run temporarily moves the renderer to a separate key panel.
  if (!view_->GetWidget() ||
      (!view_->GetWidget()->IsActive() && !WelcomePanelIsKey())) {
    return;
  }
  std::string commands;
  if (!base::ReadFileToString(input_path_, &commands) || commands.empty()) {
    return;
  }
  base::WriteFile(input_path_, "");
  RunCommands(commands);
}

void TangentTestInput::RunCommands(std::string_view commands) {
  for (const std::string& line : base::SplitString(
           commands, "\n", base::TRIM_WHITESPACE, base::SPLIT_WANT_NONEMPTY)) {
    std::vector<std::string> parts = base::SplitString(
        line, " ", base::TRIM_WHITESPACE, base::SPLIT_WANT_NONEMPTY);
    if (parts.empty()) {
      continue;
    }
    // Host-event injection: "event <json>" — the rest of the line is a raw
    // HostEvent JSON object fed straight into OnGpuiEvent, the SAME entry
    // every chrome→host message takes. This is the fuzzer's main lever:
    // space_selected / space_profile_changed / tab_closed / navigate /
    // saved_tab_* sequences exercise the full host state machine with no UI
    // driving. Unknown types fall off the dispatch table harmlessly.
    if (parts[0] == "event") {
      size_t json_start = line.find(' ');
      if (json_start != std::string::npos) {
        view_->OnGpuiEvent(line.substr(json_start + 1));
      }
      continue;
    }
    if (parts[0] == "invariants") {
      const TangentInvariantResult checked = TangentInvariants::Check();
      if (!checked.ok()) {
        for (const std::string& error : checked.errors) {
          LOG(ERROR) << "tangent-diag: invariant failure: " << error;
        }
      }
      continue;
    }
    // State snapshot: "dump" — writes the world the fuzzer needs for aimed
    // events (real space/tab uuids, profile keys, window counts, empty
    // state) to <dir>/tangent-test-state.json. Read-only; no UI driving.
    if (parts[0] == "dump") {
      WriteStateDump();
      continue;
    }
    // Keyboard: "key <name>" — a full keypress (2 parts, NO x/y) routed through
    // the SAME entry real keys take: OnKeyEvent -> ForwardKeyEventGpuiMac, so
    // the GPUI palette / inline-rename see it identically. GPUI acts on KeyDown
    // (dispatch_input -> on_key_down), so one kKeyPressed IS a full press; no
    // release is needed. <name> is a single printable char ("a", "A", "1",
    // "space") or a named key (enter/escape/backspace/tab/delete/up/down/
    // left/right). Optional "mod+..." prefixes add cmd/ctrl/alt/shift.
    if (parts[0] == "key") {
      if (parts.size() < 2) {
        continue;
      }
      int key_flags = 0;
      std::string name = parts[1];
      // Strip modifier prefixes like "cmd+", "ctrl+", "alt+", "shift+".
      for (size_t plus = name.find('+'); plus != std::string::npos;
           plus = name.find('+')) {
        std::string mod = name.substr(0, plus);
        name = name.substr(plus + 1);
        if (mod == "cmd" || mod == "meta" || mod == "super") {
          key_flags |= ui::EF_COMMAND_DOWN;
        } else if (mod == "ctrl" || mod == "control") {
          key_flags |= ui::EF_CONTROL_DOWN;
        } else if (mod == "alt" || mod == "option") {
          key_flags |= ui::EF_ALT_DOWN;
        } else if (mod == "shift") {
          key_flags |= ui::EF_SHIFT_DOWN;
        }
      }
      ui::KeyboardCode key_code = ui::VKEY_UNKNOWN;
      char16_t character = 0;
      if (name == "enter" || name == "return") {
        key_code = ui::VKEY_RETURN;
      } else if (name == "escape" || name == "esc") {
        key_code = ui::VKEY_ESCAPE;
      } else if (name == "backspace") {
        key_code = ui::VKEY_BACK;
      } else if (name == "delete") {
        key_code = ui::VKEY_DELETE;
      } else if (name == "tab") {
        key_code = ui::VKEY_TAB;
      } else if (name == "up") {
        key_code = ui::VKEY_UP;
      } else if (name == "down") {
        key_code = ui::VKEY_DOWN;
      } else if (name == "left") {
        key_code = ui::VKEY_LEFT;
      } else if (name == "right") {
        key_code = ui::VKEY_RIGHT;
      } else if (name == "space") {
        key_code = ui::VKEY_SPACE;
        character = u' ';
      } else if (name.size() == 1) {
        char c = name[0];
        if (c >= 'a' && c <= 'z') {
          key_code = static_cast<ui::KeyboardCode>(ui::VKEY_A + (c - 'a'));
          character = static_cast<char16_t>(c);
        } else if (c >= 'A' && c <= 'Z') {
          key_code = static_cast<ui::KeyboardCode>(ui::VKEY_A + (c - 'A'));
          character = static_cast<char16_t>(c);
          key_flags |= ui::EF_SHIFT_DOWN;
        } else if (c >= '0' && c <= '9') {
          key_code = static_cast<ui::KeyboardCode>(ui::VKEY_0 + (c - '0'));
          character = static_cast<char16_t>(c);
        } else {
          continue;
        }
      } else {
        continue;
      }
      // Legacy KeyboardCode ctor (ui/events/event.h:824, impl event.cc:833)
      // derives code_ via UsLayoutKeyboardCodeToDomCode(key_code), so no
      // DomCode literal is needed here (event.h only forward-declares DomCode).
      // set_character() (event.h:874) carries the DomKey the GPUI side reads as
      // keystroke.key_char / that GpuiKeyName lowercases into keystroke.key.
      ui::KeyEvent key_event(ui::EventType::kKeyPressed, key_code, key_flags,
                             base::TimeTicks::Now());
      if (character) {
        key_event.set_character(character);
      }
      view_->OnKeyEvent(&key_event);
      continue;
    }
    if (parts.size() < 3) {
      continue;
    }
    int x = 0;
    int y = 0;
    if (!base::StringToInt(parts[1], &x) || !base::StringToInt(parts[2], &y)) {
      continue;
    }
    // "scroll-run x y": drive the same wheel path continuously for four
    // seconds. The 50 ms command poll alone cannot exercise a 120 Hz list.
    // Use elapsed time so a stall never queues a burst of old wheel ticks.
    if (parts[0] == "scroll-run") {
      scroll_timer_.Start(
          FROM_HERE, base::Milliseconds(4),
          base::BindRepeating(
              [](TangentTestInput* input, gfx::Point point,
                 base::TimeTicks start, int& last) {
                const auto now = base::TimeTicks::Now();
                const auto elapsed = now - start;
                if (elapsed >= base::Seconds(4) || !input->view_->GetWidget() ||
                    !input->view_->GetWidget()->IsActive()) {
                  input->scroll_timer_.Stop();
                  return;
                }
                const int ms = elapsed.InMilliseconds();
                const int offset = ms < 2000 ? -ms : ms - 4000;
                ui::MouseWheelEvent wheel(gfx::Vector2d(0, offset - last),
                                          point, point, now, 0, 0);
                last = offset;
                input->view_->OnMouseEvent(&wheel);
              },
              base::Unretained(this), gfx::Point(x, y), base::TimeTicks::Now(),
              base::OwnedRef(0)));
      continue;
    }
    // "scroll x y dx dy": a synthetic trackpad wheel tick (drives the
    // two-finger space swipe headlessly). MouseWheelEvent is-a MouseEvent,
    // so the normal routing (incl. GPUI forwarding) applies.
    if (parts[0] == "scroll") {
      if (parts.size() < 5) {
        continue;
      }
      int delta_x = 0;
      int delta_y = 0;
      if (!base::StringToInt(parts[3], &delta_x) ||
          !base::StringToInt(parts[4], &delta_y)) {
        continue;
      }
      gfx::Point wheel_point(x, y);
      ui::MouseWheelEvent wheel(gfx::Vector2d(delta_x, delta_y), wheel_point,
                                wheel_point, base::TimeTicks::Now(), 0, 0);
      view_->OnMouseEvent(&wheel);
      continue;
    }
    ui::EventType type;
    int flags = ui::EF_LEFT_MOUSE_BUTTON;
    int changed = ui::EF_LEFT_MOUSE_BUTTON;
    if (parts[0] == "down") {
      type = ui::EventType::kMousePressed;
    } else if (parts[0] == "up") {
      type = ui::EventType::kMouseReleased;
    } else if (parts[0] == "rdown") {
      type = ui::EventType::kMousePressed;
      flags = ui::EF_RIGHT_MOUSE_BUTTON;
      changed = ui::EF_RIGHT_MOUSE_BUTTON;
    } else if (parts[0] == "rup") {
      type = ui::EventType::kMouseReleased;
      flags = ui::EF_RIGHT_MOUSE_BUTTON;
      changed = ui::EF_RIGHT_MOUSE_BUTTON;
    } else if (parts[0] == "drag") {
      type = ui::EventType::kMouseDragged;
      changed = 0;
    } else if (parts[0] == "move") {
      type = ui::EventType::kMouseMoved;
      flags = 0;
      changed = 0;
    } else {
      continue;
    }
    gfx::Point point(x, y);
    ui::MouseEvent event(type, point, point, base::TimeTicks::Now(), flags,
                         changed);
    view_->OnMouseEvent(&event);
  }
}

void TangentTestInput::WriteStateDump() {
  base::DictValue root;
  root.Set("active_space", view_->ActiveSpaceIdString());
  root.Set("empty_state", view_->empty_state_);
  base::ListValue spaces_list;
  ProfileManager* profile_manager = g_browser_process->profile_manager();
  base::FilePath user_data_dir;
  base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir);
  TangentWorkspaceService* workspace_service =
      TangentWorkspaceService::GetInstance();
  const workspace::WorkspaceSnapshot workspace_snapshot =
      workspace_service->CatalogSnapshot();
  for (const workspace::SpaceRecord& space : workspace_snapshot.spaces) {
    base::DictValue space_dict;
    const std::string space_id = space.id.value();
    space_dict.Set("id", space_id);
    space_dict.Set("profile_key", space.profile_key.value());
    const std::optional<workspace::DurableProfileKey> durable_profile =
        workspace::DurableProfileKey::CreateExact(space.profile_key.value());
    Profile* space_profile =
        profile_manager && durable_profile
            ? profile_manager->GetProfileByPath(
                  user_data_dir.Append(durable_profile->basename().path()))
            : nullptr;
    Browser* space_host =
        space_profile
            ? TangentWorkspaceService::GetInstance()->SpaceHostBrowser(space_id)
            : nullptr;
    TabStripModel* space_model =
        space_host ? space_host->tab_strip_model() : nullptr;
    Browser* favorites_host =
        space_profile
            ? TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
                  space_profile)
            : nullptr;
    TabStripModel* favorites_model =
        favorites_host ? favorites_host->tab_strip_model() : nullptr;
    base::ListValue tab_list;
    base::ListValue tab_details;
    for (int index = 0; space_model && index < space_model->count(); ++index) {
      content::WebContents* contents = space_model->GetWebContentsAt(index);
      if (contents && !contents->IsBeingDestroyed()) {
        const std::string tab_id =
            TangentTabId::GetOrCreate(contents).AsLowercaseString();
        tab_list.Append(tab_id);
        base::DictValue detail;
        detail.Set("id", tab_id);
        const std::optional<split_tabs::SplitTabId> split_id =
            space_model->GetSplitForTab(index);
        detail.Set("split_id", split_id ? split_id->ToString() : std::string());
        detail.Set("claimed_viewport", workspace_service->DisplayingViewportId(
                                           space.profile_key.value(), tab_id));
        tab_details.Append(std::move(detail));
      }
    }
    content::WebContents* active_contents =
        space_model ? space_model->GetActiveWebContents() : nullptr;
    space_dict.Set(
        "active_tab",
        active_contents
            ? TangentTabId::GetOrCreate(active_contents).AsLowercaseString()
            : std::string());
    space_dict.Set("profile_loaded", space_profile != nullptr);
    space_dict.Set("tabs", std::move(tab_list));
    space_dict.Set("tab_details", std::move(tab_details));
    base::ListValue saved_list;
    TangentSavedTabBridge* saved_bridge =
        TangentSavedTabBridge::GetForProfile(space_profile);
    if (saved_bridge) {
      // Space rows plus the profile's shared favorites, mirroring the
      // GPUI projection's two walks.
      std::vector<TangentSavedTabBridge::Row> saved_rows =
          saved_bridge->FavoriteRows();
      std::vector<TangentSavedTabBridge::Row> space_rows =
          saved_bridge->RowsForSpace(base::Uuid::ParseLowercase(space_id));
      saved_rows.insert(saved_rows.end(),
                        std::make_move_iterator(space_rows.begin()),
                        std::make_move_iterator(space_rows.end()));
      for (const TangentSavedTabBridge::Row& saved_row : saved_rows) {
        base::DictValue saved_dict;
        saved_dict.Set("saved_id", saved_row.saved_id.AsLowercaseString());
        saved_dict.Set("title", base::UTF16ToUTF8(saved_row.title));
        saved_dict.Set("url", saved_row.url.spec());
        saved_dict.Set("favorite", saved_row.is_favorite);
        saved_dict.Set("folder_membership",
                       saved_row.is_favorite ? "favorites" : "space");
        saved_dict.Set("is_folder", saved_row.is_folder);
        saved_dict.Set("tab_id", saved_row.tab_id.is_valid()
                                     ? saved_row.tab_id.AsLowercaseString()
                                     : std::string());
        content::WebContents* space_instance =
            saved_row.tab_id.is_valid()
                ? TangentTabId::FindInModel(space_model, saved_row.tab_id)
                : nullptr;
        content::WebContents* favorite_instance =
            saved_row.tab_id.is_valid()
                ? TangentTabId::FindInModel(favorites_model, saved_row.tab_id)
                : nullptr;
        const char* instance_host =
            space_instance && favorite_instance
                ? "conflict"
                : (space_instance ? "space"
                                  : (favorite_instance ? "favorites" : "none"));
        content::WebContents* materialization =
            space_instance ? space_instance : favorite_instance;
        TabStripModel* instance_model =
            space_instance ? space_model
                           : (favorite_instance ? favorites_model : nullptr);
        saved_dict.Set("instance_host", instance_host);
        saved_dict.Set("loaded", materialization != nullptr);
        saved_dict.Set(
            "active",
            materialization && instance_model &&
                materialization == instance_model->GetActiveWebContents());
        saved_list.Append(std::move(saved_dict));
      }
    }
    space_dict.Set("saved_tabs", std::move(saved_list));
    spaces_list.Append(std::move(space_dict));
  }
  root.Set("spaces", std::move(spaces_list));
  base::ListValue viewports_list;
  for (const workspace::ViewportRecord& viewport :
       workspace_snapshot.viewports) {
    const workspace::SpaceRecord* committed_space =
        viewport.committed_space_id
            ? workspace_service->state().FindSpace(*viewport.committed_space_id)
            : nullptr;
    base::DictValue viewport_dict;
    viewport_dict.Set("id", viewport.id.value());
    viewport_dict.Set("focused", viewport.focused);
    viewport_dict.Set("committed_space",
                      viewport.committed_space_id
                          ? viewport.committed_space_id->value()
                          : std::string());
    base::ListValue displayed_tabs;
    for (const workspace::DisplayedTab* displayed :
         viewport.all_displayed_tabs()) {
      base::DictValue tab_dict;
      tab_dict.Set("id", displayed->tab_id.value());
      tab_dict.Set("favorite", displayed->is_favorite);
      tab_dict.Set("claimed_viewport",
                   committed_space ? workspace_service->DisplayingViewportId(
                                         committed_space->profile_key.value(),
                                         displayed->tab_id.value())
                                   : std::string());
      displayed_tabs.Append(std::move(tab_dict));
    }
    std::string presentation = "landing";
    if (viewport.displayed) {
      if (std::holds_alternative<workspace::DisplayedSplit>(
              *viewport.displayed)) {
        presentation = "split";
        const workspace::DisplayedSplit& split =
            std::get<workspace::DisplayedSplit>(*viewport.displayed);
        viewport_dict.Set("split_id", split.split_id.value());
        viewport_dict.Set("active_pane", split.active_pane);
      } else {
        presentation = "single";
      }
    } else if (workspace_service->state().RemoteActiveTab(viewport.id)) {
      presentation = "remote";
    }
    viewport_dict.Set("presentation", presentation);
    viewport_dict.Set("displayed_tabs", std::move(displayed_tabs));
    viewports_list.Append(std::move(viewport_dict));
  }
  root.Set("viewports", std::move(viewports_list));
  int browsers = 0;
  int visible = 0;
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    ++browsers;
    BrowserView* view = BrowserView::GetBrowserViewForBrowser(
        tangent::BrowserForInterface(window));
    if (view && view->GetWidget() && view->GetWidget()->IsVisible()) {
      ++visible;
    }
  }
  root.Set("browser_count", browsers);
  root.Set("visible_browser_count", visible);
  root.Set("invariants", TangentInvariants::Check().ToValue());
  std::string json;
  base::JSONWriter::Write(root, &json);
  base::WriteFile(state_path_, json);
}

}  // namespace tangent

#endif  // !defined(OFFICIAL_BUILD)
