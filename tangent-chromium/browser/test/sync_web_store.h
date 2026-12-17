// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_TEST_SYNC_WEB_STORE_H_
#define TANGENT_BROWSER_TEST_SYNC_WEB_STORE_H_

#include <dispatch/dispatch.h>
#include <fcntl.h>
#include <unistd.h>

#include <functional>
#include <map>

#include "base/functional/callback_helpers.h"
#include "base/run_loop.h"
#include "base/strings/utf_string_conversions.h"
#include "base/test/test_future.h"
#include "base/threading/thread_restrictions.h"
#include "base/timer/timer.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/webdata_services/web_data_service_factory.h"
#include "components/autofill/core/browser/webdata/autocomplete/autocomplete_entry.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service.h"
#include "components/autofill/core/common/form_field_data.h"
#include "components/webdata/common/web_data_results.h"

namespace tangent::presentation_test {

// AutocompleteSyncBridge deliberately doesn't notify UI observers. Wake on
// writes to Web Data, including its WAL. Only a fresh service reply counts.
class StoreWrites {
 public:
  StoreWrites(Profile* profile, const char* file) {
    base::ScopedAllowBlockingForTesting allow;
    auto path = profile->GetPath().AppendASCII(file);
    Watch(path);
    Watch(base::FilePath(path.value() + "-wal"));
    CHECK(!sources_.empty());
  }
  ~StoreWrites() {
    for (auto source : sources_)
      dispatch_source_cancel(source);
  }

  bool Wait(const std::function<bool()>& matches, base::TimeDelta patience) {
    const auto end = base::TimeTicks::Now() + patience;
    do {
      changed_ = false;
      if (matches())
        return true;
      if (!changed_ && base::TimeTicks::Now() < end) {
        base::RunLoop loop;
        base::OneShotTimer timeout;
        wake_ = loop.QuitClosure();
        timeout.Start(FROM_HERE, end - base::TimeTicks::Now(), wake_);
        loop.Run();
        wake_.Reset();
      }
    } while (base::TimeTicks::Now() < end);
    return false;
  }

 private:
  void Watch(const base::FilePath& path) {
    int fd = open(path.value().c_str(), O_EVTONLY);
    if (fd < 0) {
      PCHECK(errno == ENOENT);
      return;
    }
    auto source =
        dispatch_source_create(DISPATCH_SOURCE_TYPE_VNODE, fd,
                               DISPATCH_VNODE_WRITE, dispatch_get_main_queue());
    auto weak = weak_.GetWeakPtr();
    dispatch_source_set_event_handler(source, ^{
      if (weak) {
        weak->changed_ = true;
        if (weak->wake_)
          weak->wake_.Run();
      }
    });
    dispatch_source_set_cancel_handler(source, ^{
      close(fd);
    });
    sources_.push_back(source);
    dispatch_resume(source);
  }

  std::vector<dispatch_source_t> sources_;
  bool changed_ = false;
  base::RepeatingClosure wake_;
  base::WeakPtrFactory<StoreWrites> weak_{this};
};

class WebRows {
 public:
  enum class Kind { kForms, kAddresses };
  using Rows = std::map<std::string, std::string>;

  WebRows(Profile* profile, Kind kind)
      : service_(WebDataServiceFactory::GetAutofillWebDataForProfile(
            profile,
            ServiceAccessType::IMPLICIT_ACCESS)),
        forms_(kind == Kind::kForms),
        writes_(profile, "Web Data") {}

  Rows Read() {
    Rows rows;
    if (forms_) {
      Query query;
      service_->GetFormValuesForElementName(kField, u"", 2000,
                                            query.GetCallback());
      auto& result = std::get<1>(query.Get());
      CHECK(result);
      for (const auto& entry :
           static_cast<WDResult<std::vector<autofill::AutocompleteEntry>>&>(
               *result)
               .GetValue()) {
        EXPECT_TRUE(rows.emplace(base::UTF16ToUTF8(entry.key().value()),
                                 entry.date_last_used() > entry.date_created()
                                     ? "updated"
                                     : "first")
                        .second);
      }
    } else {
      for (const auto& profile : Book()) {
        EXPECT_TRUE(rows.emplace(base::UTF16ToUTF8(profile.GetRawInfo(
                                     autofill::COMPANY_NAME)),
                                 base::UTF16ToUTF8(
                                     profile.GetRawInfo(autofill::NAME_FULL)))
                        .second);
      }
    }
    return rows;
  }

  void Expect(const Rows& expected, int seconds = 15) {
    Rows actual;
    if (!writes_.Wait(
            [&] {
              actual = Read();
              return actual == expected;
            },
            base::Seconds(seconds))) {
      EXPECT_EQ(actual, expected);
    }
  }

  void Seed(const std::string& key) {
    if (forms_) {
      auto past = base::Time::Now() - base::Hours(1);
      service_->UpdateAutocompleteEntries(
          {{{kField, base::UTF8ToUTF16(key)}, past, past}});
    } else {
      Add(key);
    }
  }

  void Add(const std::string& key) {
    if (forms_) {
      autofill::FormFieldData field;
      field.set_name(kField);
      field.set_value(base::UTF8ToUTF16(key));
      service_->AddFormFields({field});
    } else {
      Address row(autofill::AddressCountryCode("US"));
      row.SetRawInfo(autofill::COMPANY_NAME, base::UTF8ToUTF16(key));
      row.SetRawInfo(autofill::ADDRESS_HOME_STREET_ADDRESS,
                     base::UTF8ToUTF16(key + " Test Street"));
      row.SetRawInfo(autofill::ADDRESS_HOME_CITY, u"Boston");
      row.SetRawInfo(autofill::ADDRESS_HOME_ZIP, u"02108");
      Name(row, "Ada M. Lovelace");
      service_->AddAutofillProfile(row, base::DoNothing());
    }
  }

  void Change(const std::string& key,
              const std::string& name = "Ada Lovelace") {
    if (forms_)
      return Add(key);
    for (auto& row : Book()) {
      if (row.GetRawInfo(autofill::COMPANY_NAME) == base::UTF8ToUTF16(key)) {
        Name(row, name);
        service_->UpdateAutofillProfile(row, base::DoNothing());
        return;
      }
    }
    FAIL() << "Missing address " << key;
  }

  void Remove(const std::string& key) {
    if (forms_) {
      service_->RemoveFormValueForElementNameAndLabel(kField, u"",
                                                      base::UTF8ToUTF16(key));
      return;
    }
    for (auto& row : Book()) {
      if (row.GetRawInfo(autofill::COMPANY_NAME) == base::UTF8ToUTF16(key)) {
        service_->RemoveAutofillProfile(row.guid(),
                                        autofill::AutofillProfileChange::REMOVE,
                                        base::DoNothing());
        return;
      }
    }
    FAIL() << "Missing address " << key;
  }

 private:
  using Address = autofill::AutofillProfile;
  using Query = base::test::TestFuture<WebDataServiceBase::Handle,
                                       std::unique_ptr<WDTypedResult>>;
  static constexpr char16_t kField[] = u"project|code";
  static void Name(Address& row, const std::string& name) {
    row.SetRawInfoWithVerificationStatus(
        autofill::NAME_FULL, base::UTF8ToUTF16(name),
        autofill::VerificationStatus::kUserVerified);
    EXPECT_TRUE(row.FinalizeAfterImport());
  }
  std::vector<Address> Book() {
    Query query;
    service_->GetAutofillProfiles(query.GetCallback());
    auto& result = std::get<1>(query.Get());
    CHECK(result);
    return static_cast<WDResult<std::vector<Address>>&>(*result).GetValue();
  }

  scoped_refptr<autofill::AutofillWebDataService> service_;
  const bool forms_;
  StoreWrites writes_;
};

}  // namespace tangent::presentation_test
#endif  // TANGENT_BROWSER_TEST_SYNC_WEB_STORE_H_
