// Copyright 2026 The Tangent Authors
#include "tangent/browser/sync/archive_reporter.h"

#include <algorithm>
#include <cmath>
#include <optional>
#include <tuple>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "tangent/browser/sync/observed_channel.h"

namespace tangent {
namespace {

// Whole milliseconds, as in the account.
double ToMs(base::Time time) {
  return static_cast<double>(time.InMillisecondsSinceUnixEpoch());
}

std::optional<base::Time> ToTime(const base::Value* value) {
  const std::optional<double> ms = value ? value->GetIfDouble() : std::nullopt;
  if (!ms || *ms <= 0) {
    return std::nullopt;
  }
  return base::Time::FromMillisecondsSinceUnixEpoch(*ms);
}

base::DictValue ToDict(const ArchivedTab& tab, bool has_space) {
  base::ListValue pages;
  for (const ArchivedPage& page : tab.pages) {
    base::DictValue row;
    row.Set("id", page.tab_id.AsLowercaseString());
    row.Set("url", page.url.spec());
    row.Set(page.renamed ? "label" : "title", page.title);
    row.Set("at", ToMs(page.visited));
    if (page.popup) {
      row.Set("popup", true);
    }
    pages.Append(std::move(row));
  }
  base::DictValue dict;
  dict.Set("space", has_space ? tab.space_id : std::string());
  dict.Set("archived", ToMs(tab.archived));
  if (tab.pages.size() > 1) {
    dict.Set("split", tab.stacked ? "stacked" : "side-by-side");
    dict.Set("share", static_cast<int>(std::lround(tab.ratio * 10000)));
  }
  dict.Set("pages", std::move(pages));
  return dict;
}

// Nothing if the archive couldn't hold it, or couldn't read it again.
std::optional<ArchivedTab> FromDict(const base::DictValue& dict) {
  const std::string* const space = dict.FindString("space");
  const std::optional<base::Time> archived = ToTime(dict.Find("archived"));
  const base::ListValue* const pages = dict.FindList("pages");
  if (!space || !archived || !pages || pages->empty()) {
    return std::nullopt;
  }
  ArchivedTab tab;
  tab.space_id = *space;
  tab.archived = *archived;
  if (const std::string* const split = dict.FindString("split")) {
    tab.stacked = *split == "stacked";
  }
  const double ratio = dict.FindDouble("share").value_or(5000) / 10000;
  tab.ratio = ratio > 0 && ratio < 1 ? ratio : 0.5;
  for (const base::Value& value : *pages) {
    const base::DictValue& row = value.GetDict();
    const std::string* const id = row.FindString("id");
    const std::string* const url = row.FindString("url");
    const std::string* const title = row.FindString("title");
    const std::string* const label = row.FindString("label");
    if (!id || !url) {
      return std::nullopt;
    }
    ArchivedPage page;
    page.tab_id = base::Uuid::ParseLowercase(*id);
    page.url = GURL(*url);
    page.renamed = !!label;
    page.title = label ? *label : title ? *title : std::string();
    page.visited = ToTime(row.Find("at")).value_or(*archived);
    if (!page.tab_id.is_valid() || !TabArchive::CanRecord(page.url)) {
      return std::nullopt;
    }
    tab.pages.push_back(std::move(page));
  }
  return tab;
}

}  // namespace

ArchiveReporter::ArchiveReporter(const SyncPort& port,
                                 const std::string& profile,
                                 TabArchive& archive,
                                 HasSpace has_space,
                                 base::RepeatingClosure failed)
    : archive_(&archive),
      has_space_(std::move(has_space)),
      failed_(std::move(failed)),
      channel_(nullptr, observed::tangent_observed_api()->release_archive) {
  channel_.reset(observed::tangent_observed_api()->open_archive(
      &port, profile.data(), profile.size(),
      observed::Post(base::BindRepeating(&ArchiveReporter::Receive,
                                         weak_.GetWeakPtr()))));
  observation_.Observe(archive_);
  OnTabArchiveChanged();
}

ArchiveReporter::~ArchiveReporter() {
  OnTabArchiveShutdown();
}

void ArchiveReporter::OnTabArchiveShutdown() {
  weak_.InvalidateWeakPtrs();
  observation_.Reset();
  archive_ = nullptr;
  channel_.reset();
}

void ArchiveReporter::OnTabArchiveChanged() {
  if (!channel_) {
    failed_.Run();
    return;
  }
  // A list that can't be read says nothing about what is archived.
  if (archive_->state() != TabArchive::State::kReady) {
    return;
  }
  base::ListValue tabs;
  for (const ArchivedTab& tab : archive_->entries()) {
    tabs.Append(ToDict(tab, has_space_.Run(tab.space_id)));
  }
  // Times are whole numbers, too large for an int.
  const std::optional<std::string> list =
      base::WriteJsonWithOptions(base::DictValue()
                                     .Set("number", ++number_)
                                     .Set("found", archive_->found())
                                     .Set("tabs", std::move(tabs)),
                                 base::OPTIONS_OMIT_DOUBLE_TYPE_PRESERVATION);
  // It returns false once sync has ended. The next start compares again.
  if (list) {
    std::ignore = observed::tangent_observed_api()->submit_archive(
        channel_.get(), list->data(), list->size());
  }
}

void ArchiveReporter::Receive(std::string reply) {
  const std::optional<base::DictValue> answer =
      base::JSONReader::ReadDict(reply, base::JSON_PARSE_RFC);
  if (!answer || answer->contains("error")) {
    failed_.Run();
  } else if (answer->contains("wake")) {
    OnTabArchiveChanged();
  } else if (answer->FindInt("number") == number_) {
    Apply(*answer);
  }
}

void ArchiveReporter::Apply(const base::DictValue& changes) {
  std::vector<base::Uuid> gone;
  for (const base::Value& value : *changes.FindList("remove")) {
    const base::DictValue& row = value.GetDict();
    const base::Uuid id = base::Uuid::ParseLowercase(*row.FindString("id"));
    const std::optional<double> archived = row.FindDouble("archived");
    // The list may have changed since. Only this version of it goes.
    if (std::ranges::any_of(archive_->entries(), [&](const ArchivedTab& tab) {
          return ToMs(tab.archived) == archived &&
                 std::ranges::contains(tab.pages, id, &ArchivedPage::tab_id);
        })) {
      gone.push_back(id);
    }
  }
  TabArchive::Entries added;
  for (const base::Value& value : *changes.FindList("add")) {
    if (std::optional<ArchivedTab> tab = FromDict(value.GetDict())) {
      added.push_back(std::move(*tab));
    }
  }
  for (const base::Uuid& id : gone) {
    archive_->ForgetTab(id);
  }
  if (!added.empty()) {
    archive_->Add(std::move(added), base::DoNothing());
  }
}

}  // namespace tangent
