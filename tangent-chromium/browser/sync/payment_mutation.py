# Copyright 2026 The Tangent Authors. All rights reserved.
"""Produce a disposable test-only translation unit for negative controls."""

from pathlib import Path
import sys

source = Path(sys.argv[1]).read_text()


def replace(original, changed):
    global source
    assert source.count(original) == 1, original
    source = source.replace(original, changed)


replace('#include <set>', '#include <set>\n#include "base/command_line.h"')
replace('int kRecorderKey;', '''int kRecorderKey;

bool Fault(std::string_view name) {
  return base::CommandLine::ForCurrentProcess()->GetSwitchValueASCII(
      "payment-fault") == name;
}''')
replace('auto value = base::WriteJson(fields);', '''
  if (Fault("nickname")) {
    if (auto* name = fields.FindString("nickname")) {
      fields.Set("nickname", *name + "!");
    }
  }
  auto value = base::WriteJson(fields);''')
replace('change_processor()->Put(key, std::move(data), changes.get());',
        'if (!Fault("listing")) change_processor()->Put(key, std::move(data), changes.get());')
replace('if (removed) {', '''syncer::MetadataBatch prior;
  if (Fault("sequence")) CHECK(metadata().GetAllSyncMetadata(PREFERENCES, &prior));
  if (removed && Fault("range")) {
    std::vector<std::unique_ptr<CreditCard>> other;
    CHECK(payments().GetCreditCards(&other));
    for (const auto& card : other) {
      change_processor()->Delete("card\\n" + card->guid(), syncer::DeletionOrigin::Unspecified(), &store);
    }
  }
  if (removed && !Fault("deletion")) {''')
replace('  } else {\n    auto data = Read(key);', '  } else if (!removed) {\n    auto data = Read(key);')
replace('backend_->NotifyOnAutofillChangedBySync(', 'if (!Fault("windows")) backend_->NotifyOnAutofillChangedBySync(')
replace('if (change.data_model().record_type() == CreditCard::RecordType::kLocalCard)',
        'if (Fault("wallet") || change.data_model().record_type() == CreditCard::RecordType::kLocalCard)')
replace('card.set_cvc(old->cvc());', 'if (!Fault("cvc")) card.set_cvc(old->cvc());')
replace('store.refused.emplace(key, specifics);', 'if (!Fault("refusal")) store.refused.emplace(key, specifics);')
replace('if (kept.has_preference()) {', 'if (kept.has_preference() && Fault("retry")) continue;\n          if (kept.has_preference()) {')
replace('} else if (!entry->is_deleted() && !present.contains(key))',
        '} else if (!Fault("orphan") && !entry->is_deleted() && !present.contains(key))')
replace('return std::make_unique<syncer::MutableDataBatch>();', 'if (Fault("debug")) return ReadAll();\n  return std::make_unique<syncer::MutableDataBatch>();')
replace('if (!change_processor()->GetError() && !transaction.Commit())',
        'if ((Fault("local-rollback") || !change_processor()->GetError()) && !transaction.Commit())')
replace('return !change_processor()->GetError();', 'return Fault("remote-rollback") || !change_processor()->GetError();')
replace('if (change->type() == syncer::EntityChange::ACTION_DELETE) {',
        '''if (Fault("delivery")) continue;
      if (change->type() == syncer::EntityChange::ACTION_DELETE) {''')
replace('change_processor()->Put(key, std::move(data), &store);', '''
    if (Fault("usage")) data->specifics.mutable_preference()->mutable_value()->append(" ");
    change_processor()->Put(key, std::move(data), &store);''')
replace('refused_local_hashes_.erase(key);\n  if ((Fault("local-rollback")', '''
  if (Fault("row") && removed) return;
  if (Fault("sequence") && prior.GetAllMetadata().contains(key)) {
    CHECK(metadata().UpdateEntityMetadata(PREFERENCES, key, *prior.GetAllMetadata().at(key)));
  }
  if (Fault("digest") && !removed) {
    auto hash = base::SHA1HashString(Read(key)->specifics.SerializeAsString());
    auto* db = backend_->GetDatabase()->GetSQLConnection();
    CHECK(db->Execute("CREATE TABLE stray_digest(value BLOB)"));
    sql::Statement s(db->GetUniqueStatement("INSERT INTO stray_digest VALUES(?)"));
    s.BindBlob(0, hash);
    CHECK(s.Run());
  }
  refused_local_hashes_.erase(key);
  if ((Fault("local-rollback")''')
replace('#include "sql/database.h"', '#include "sql/database.h"\n#include "sql/statement.h"')
replace('if (number.empty() || !base::ContainsOnlyChars(number,', '''
  if (number.empty() && Fault("unreadable")) number = u"0";
  if (number.empty() || !base::ContainsOnlyChars(number,''')
replace('card.set_billing_address_id(base::UTF16ToUTF8(text("address")));',
        'if (!Fault("billing")) card.set_billing_address_id(base::UTF16ToUTF8(text("address")));')
replace('if (!iban.value().empty()) {', 'if (Fault("unreadable") && iban.value().empty()) fields.Set("iban", "0");\n  if (!iban.value().empty()) {')
Path(sys.argv[3]).write_text(source)
source = '#include "base/command_line.h"\n' + Path(sys.argv[2]).read_text()
replace('wire.set_version(change->base_version);', '''
    const auto fault = base::CommandLine::ForCurrentProcess()->GetSwitchValueASCII("payment-fault");
    wire.set_version(fault == "version" ? -1 : change->base_version);''')
replace('wire.set_deleted(entity.is_deleted());', '''
    static int offer = 0;
    if (fault == "reoffer" && ++offer % 3 == 0) wire.set_mtime(wire.mtime() + 1);
    wire.set_deleted(entity.is_deleted());''')
Path(sys.argv[4]).write_text(source)
