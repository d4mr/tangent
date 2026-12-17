# Copyright 2026 The Tangent Authors. All rights reserved.
"""Build disposable negative controls for the catalog unit tests."""
from pathlib import Path
import sys

def change(before, after):
    global source
    assert source.count(before) == 1, before
    source = source.replace(before, after)

for original, out in zip(sys.argv[1:4],sys.argv[4:]):
    source = Path(original).read_text()
    source = '#include "base/command_line.h"\n'+source
    change('namespace tangent {\nnamespace {', '''namespace tangent {
namespace {
bool Fault(std::string_view name) {
  return base::CommandLine::ForCurrentProcess()->GetSwitchValueASCII("catalog-fault") == name;
}
''')
    if 'catalog_recorder' in original:
        change('dict_->Set(kState, base::Base64Encode(state.SerializeAsString()));','''auto saved = state;
    if (Fault("marker"))
      saved.mutable_progress_marker()->clear_token();
    dict_->Set(kState, base::Base64Encode(saved.SerializeAsString()));''')
        change('dict_->EnsureDict(kEntities)->Set(\n        key, base::Base64Encode(data.SerializeAsString()));','''auto saved = data;
    if (data.sequence_number() > data.acked_sequence_number()) {
      if (Fault("base")) saved.set_server_version(data.server_version()+1);
      if (Fault("sequence")) saved.set_sequence_number(data.sequence_number()+1);
      if (Fault("tombstone")) saved.set_is_deleted(false);
      if (Fault("early")) saved.set_acked_sequence_number(data.sequence_number());
    }
    dict_->EnsureDict(kEntities)->Set(key, base::Base64Encode(saved.SerializeAsString()));''')
        change('  active_ = false;', '  if (Fault("signout")) return;\n  active_ = false;')
        change('base::StringToInt64(state.progress_marker().token(), &marker) &&\n      marker >= 0;', '(Fault("progress") || (base::StringToInt64(state.progress_marker().token(), &marker) && marker >= 0));')
        change('  auto requests = Pending()->Clone();','  if (Fault("replay")) return;\n  auto requests = Pending()->Clone();')
        change('  if (pending && pending->Remove(id))', '  if (!Fault("manual") && pending && pending->Remove(id))')
        change('    pending->Set(id, std::move(*fields));','    if (!Fault("replace") || !pending->contains(id)) pending->Set(id, std::move(*fields));')
        change('    change_processor()->Put(key, Entity(key, *json), changes.get());','''    if (Fault("move")) {
      auto copy = fields->Clone();
      copy.Set("order","f");
      json = base::WriteJson(copy);
    }
    change_processor()->Put(key, Entity(key, *json), changes.get());''')
        change('  change_processor()->ModelReadyToSync(std::move(batch));','''  if (Fault("reopen") && dict.contains(kState))
    batch = std::make_unique<syncer::MetadataBatch>();
  change_processor()->ModelReadyToSync(std::move(batch));''')
        change('    pref->set_value(json);'.strip(),'''pref->set_value(json);
  if (Fault("title")) {
    auto fields = base::JSONReader::ReadDict(json, base::JSON_PARSE_RFC);
    fields->Set("title","Wrong");
    pref->set_value(*base::WriteJson(*fields));
  }''')
    if 'profile_recorder' in original:
        change('return check && check.Run(id);', 'return Fault("gate") || (check && check.Run(id));')
        change('  if (creating_.contains(id) || closing_.contains(id))','  if ((!Fault("creation") && creating_.contains(id)) || closing_.contains(id))')
        change('  if (prefs_->ReadOnly())','  if (Fault("disk")) metadata.Remove("pending");\n  if (prefs_->ReadOnly())')
        change('if (entry && renaming_ == id', 'if (!Fault("echo") && entry && renaming_ == id')
        change('  if (!active() || !PendingDeletion(id)', '  if (Fault("policy") && PendingDeletion(id)) return true;\n  if (!active() || !PendingDeletion(id)')
    if 'space_recorder' in original:
        change('  return registry_->PersistRecording(Current(), std::move(dict));','''  if (Fault("disk")) dict.Remove("pending");
  return registry_->PersistRecording(Current(), std::move(dict));''')
        change('  if (registry_->durable_authority_unestablished() ||','  if (Fault("references")) return true;\n  if (registry_->durable_authority_unestablished() ||')
        change('std::lround(row.theme_grain * 100)', 'std::lround(row.theme_grain * (Fault("theme") ? 10 : 100))')
        change('host_->Select(window, first);','if (!Fault("windows")) host_->Select(window, first);')
        change('|| !ClosingAllowed(id))','|| (!Fault("late-tabs") && !ClosingAllowed(id)))')
        change('if (row != rows.end() && !fields->FindDict("theme")) {', 'if (!Fault("older") && row != rows.end() && !fields->FindDict("theme")) {')
        change('  if (!Arrange(dict, Ids(Current())).empty() && !Save(std::move(dict))) {','''  auto ids = Ids(Current());
  if (Fault("legacy") && !dict.contains("orders")) std::ranges::reverse(ids);
  if (!Arrange(dict, ids).empty() && !Save(std::move(dict))) {''')
    Path(out).write_text(source)
