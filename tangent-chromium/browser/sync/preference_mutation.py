# Copyright 2026 The Tangent Authors. All rights reserved.
"""Make a disposable test translation unit with one fault per test family."""

from pathlib import Path
import sys

source = Path(sys.argv[1]).read_text()


def change(before, after):
    global source
    assert source.count(before) == 1, before
    source = source.replace(before, after)


change('#include <cmath>', '''#include <cmath>
#include "base/command_line.h"
#include "testing/gtest/include/gtest/gtest.h"''')
change('bool Protected(', '''bool Fault(std::string_view name) {
  if (!base::CommandLine::ForCurrentProcess()->HasSwitch("preference-faults"))
    return false;
  auto* info = testing::UnitTest::GetInstance()->current_test_info();
  if (!info)
    return false;
  std::string_view test(info->name());
  return test.substr(0, test.find('/')) == name;
}

bool Protected(''')
change('''    dict_->EnsureDict(kEntities)->Set(
        key, base::Base64Encode(data.SerializeAsString()));''','''    bool pending = data.sequence_number() > data.acked_sequence_number();
    if (Fault("Join") ||
        (Fault("Change") && data.sequence_number() > 1) ||
        (Fault("Deletion") && data.is_deleted()) ||
        (Fault("LateAnswerCannotConfirm") && pending) ||
        (Fault("RetryKeepsSequence") && pending && data.sequence_number() > 1))
      return true;
    auto written = data;
    if (Fault("UnseenUpdateKeepsOldBase") && pending && data.server_version() > 0)
      written.set_server_version(data.server_version() + 1);
    if (Fault("FailedProfileLeavesOtherRunning"))
      written.set_acked_sequence_number(0);
    if (Fault("EqualMillisecondEditsConverge"))
      written.clear_modification_time();
    dict_->EnsureDict(kEntities)->Set(
        key, base::Base64Encode(written.SerializeAsString()));''')
change('dict_->EnsureDict(kEntities)->Remove(key);',
       'if (!Fault("Deletion")) dict_->EnsureDict(kEntities)->Remove(key);')
change('if (extra.contains(path))','''if (Fault("RegisteredChoicesAgreeWithRust") && path == prefs::kGrayscaleThemeEnabled)
    return false;
  if (extra.contains(path))''')
change('auto retry = kept->Clone();','''if (Fault("RefusedRetriedOrReplaced")) return;
    auto retry = kept->Clone();''')
change('  if (!user)\n    return rows;', '''  if (Fault("PolicyAndIncomingChanges") && prefs_->IsManagedPreference(path))
    user = &prefs_->GetValue(path);
  if (!user)
    return rows;''')
change('rule->contains("expiration") ||\n            rule->contains("lifetime")', '''(!Fault("OnlyDurableUserChoices") &&
                      (rule->contains("expiration") || rule->contains("lifetime")))''')
change('if (!remember)\n      expected_.reset();', 'if (!remember && !Fault("NormalizedChoicesNeverEcho")) expected_.reset();')
change('    prefs_->Set(path, *value);', '''    if (Fault("TwoDevicesAllForms") && value->is_dict()) {
      auto merged = prefs_->GetDict(path).Clone();
      merged.Merge(value->GetDict().Clone());
      prefs_->SetDict(path, std::move(merged));
      return;
    }
    prefs_->Set(path, *value);''')
change('    edited.insert(name);', '''    if (Fault("ReentrantUserChangeSurvivesApply") && !applying_.empty()) return;
    edited.insert(name);''')
change('      change_processor()->Delete(name,', '''      if (Fault("LostCreationAnswerFollowedByReset") || Fault("OfflineEditResetAndReopen"))
        return;
      change_processor()->Delete(name,''')
change('    Set(name, value ? &*value : nullptr);', '''    if (!Fault("IndependentLossDamageAndBackup") || Find(name))
      Set(name, value ? &*value : nullptr);''')
change('                             : !present)', '''                             : (!present && !Fault("MissingValueAndTamperedSecureMetadata")))''')
change('    change_processor()->Put(name, std::move(data), changes.get());', '''    static base::NoDestructor<std::set<std::string>> listed;
    if (Fault("EmptyAccountRejoins") && !listed->insert(name).second) continue;
    change_processor()->Put(name, std::move(data), changes.get());''')
Path(sys.argv[2]).write_text(source)
