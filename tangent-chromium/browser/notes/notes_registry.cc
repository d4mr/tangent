// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/notes/notes_registry.h"

#include <algorithm>
#include <optional>
#include <utility>

#include "base/files/file_util.h"
#include "base/files/important_file_writer.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "base/strings/string_number_conversions.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "chrome/common/chrome_paths.h"

namespace tangent {

// static
NotesRegistry* NotesRegistry::GetInstance() {
  static base::NoDestructor<NotesRegistry> instance;
  return instance.get();
}

NotesRegistry::NotesRegistry() {
  Load();
}

std::vector<Note> NotesRegistry::NotesForSpace(
    const std::string& space_id) const {
  std::vector<Note> result;
  for (const Note& note : notes_) {
    if (note.space_id == space_id) {
      result.push_back(note);
    }
  }
  // Newest-created first (the order the GPUI panel renders).
  std::sort(result.begin(), result.end(),
            [](const Note& a, const Note& b) {
              return a.created_time > b.created_time;
            });
  return result;
}

std::string NotesRegistry::CreateNote(const std::string& space_id) {
  Note note;
  note.id = base::Uuid::GenerateRandomV4().AsLowercaseString();
  note.space_id = space_id;
  const int64_t now = base::Time::Now().ToTimeT();
  note.created_time = now;
  note.updated_time = now;
  std::string id = note.id;
  notes_.push_back(std::move(note));
  Save();
  return id;
}

void NotesRegistry::UpdateNote(const std::string& id,
                               const std::string& title,
                               const std::string& body) {
  for (Note& note : notes_) {
    if (note.id == id) {
      note.title = title;
      note.body = body;
      note.updated_time = base::Time::Now().ToTimeT();
      Save();
      return;
    }
  }
}

void NotesRegistry::DeleteNote(const std::string& id) {
  for (auto it = notes_.begin(); it != notes_.end(); ++it) {
    if (it->id == id) {
      notes_.erase(it);
      Save();
      return;
    }
  }
}

base::FilePath NotesRegistry::StoragePath() const {
  base::FilePath user_data_dir;
  if (!base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    return base::FilePath();
  }
  return user_data_dir.Append("TangentNotes.json");
}

void NotesRegistry::Load() {
  // TODO(tangent): move file IO off the UI thread once the model settles.
  base::FilePath path = StoragePath();
  if (path.empty()) {
    return;
  }
  std::string contents;
  if (!base::ReadFileToString(path, &contents)) {
    return;  // First run.
  }
  std::optional<base::Value> parsed =
      base::JSONReader::Read(contents, base::JSON_PARSE_RFC);
  if (!parsed || !parsed->is_dict()) {
    LOG(WARNING) << "TangentNotes.json unparseable; starting fresh";
    return;
  }
  const base::DictValue& root = parsed->GetDict();
  const base::ListValue* notes = root.FindList("notes");
  if (!notes) {
    return;
  }
  for (const base::Value& entry : *notes) {
    if (!entry.is_dict()) {
      continue;
    }
    const base::DictValue& dict = entry.GetDict();
    const std::string* id = dict.FindString("id");
    const std::string* space_id = dict.FindString("space_id");
    if (!id || !space_id) {
      continue;
    }
    Note note;
    note.id = *id;
    note.space_id = *space_id;
    const std::string* title = dict.FindString("title");
    const std::string* body = dict.FindString("body");
    note.title = title ? *title : std::string();
    note.body = body ? *body : std::string();
    // Timestamps are stored as strings (unix seconds) to sidestep base::Value's
    // 32-bit int / lossy-double timestamp handling.
    if (const std::string* created = dict.FindString("created_time")) {
      base::StringToInt64(*created, &note.created_time);
    }
    if (const std::string* updated = dict.FindString("updated_time")) {
      base::StringToInt64(*updated, &note.updated_time);
    }
    notes_.push_back(std::move(note));
  }
}

void NotesRegistry::Save() {
  base::FilePath path = StoragePath();
  if (path.empty()) {
    return;
  }

  base::ListValue notes;
  for (const Note& note : notes_) {
    base::DictValue entry;
    entry.Set("id", note.id);
    entry.Set("space_id", note.space_id);
    entry.Set("title", note.title);
    entry.Set("body", note.body);
    entry.Set("created_time", base::NumberToString(note.created_time));
    entry.Set("updated_time", base::NumberToString(note.updated_time));
    notes.Append(std::move(entry));
  }
  base::DictValue root;
  root.Set("notes", std::move(notes));

  std::optional<std::string> json = base::WriteJsonWithOptions(
      root, base::JSONWriter::OPTIONS_PRETTY_PRINT);
  if (json &&
      !base::ImportantFileWriter::WriteFileAtomically(path, *json)) {
    LOG(ERROR) << "Failed to persist Tangent notes to " << path;
  }
}

}  // namespace tangent
