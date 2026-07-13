// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_NOTES_NOTES_REGISTRY_H_
#define TANGENT_BROWSER_NOTES_NOTES_REGISTRY_H_

#include <string>
#include <vector>

#include "base/files/file_path.h"
#include "base/no_destructor.h"

namespace tangent {

struct Note {
  std::string id;         // uuid (base::Uuid V4, lowercase)
  std::string space_id;   // owning space id string
  std::string title;
  std::string body;
  int64_t created_time = 0;  // orders the list; never changes after create
  int64_t updated_time = 0;  // bumped on every save; surfaced via FFI
};

// Process-global registry of Notes, persisted OUTSIDE any profile (notes are
// per-space, and a space may be backed by any profile) in
// User Data/TangentNotes.json. Mirrors BoostRegistry: NoDestructor singleton,
// synchronous JSON load on construction and Save() on every mutation.
class NotesRegistry {
 public:
  static NotesRegistry* GetInstance();

  NotesRegistry(const NotesRegistry&) = delete;
  NotesRegistry& operator=(const NotesRegistry&) = delete;

  const std::vector<Note>& notes() const { return notes_; }

  // Returns copies of `space_id`'s notes, newest-created first (the order the
  // GPUI panel renders). Copies, not pointers, so the result survives the next
  // mutation.
  std::vector<Note> NotesForSpace(const std::string& space_id) const;

  // Creates a fresh empty note (new uuid, empty title/body, created_time ==
  // updated_time == now) in `space_id`, persists, and returns the new note id.
  std::string CreateNote(const std::string& space_id);

  // Updates an existing note's title/body and bumps updated_time to now, then
  // persists. No-op when `id` is unknown.
  void UpdateNote(const std::string& id,
                  const std::string& title,
                  const std::string& body);

  // Removes the note with `id` and persists. No-op when `id` is unknown.
  void DeleteNote(const std::string& id);

 private:
  NotesRegistry();
  ~NotesRegistry() = delete;  // NoDestructor singleton.

  friend class base::NoDestructor<NotesRegistry>;

  void Load();
  void Save();
  base::FilePath StoragePath() const;

  std::vector<Note> notes_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_NOTES_NOTES_REGISTRY_H_
