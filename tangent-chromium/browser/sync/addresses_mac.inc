// Copyright 2026 The Tangent Authors
namespace {
using AddressBook = autofill::AddressDataManager;
using AddressEntry = autofill::AutofillProfile;
constexpr auto kLocalAddress = AddressEntry::RecordType::kLocalOrSyncable;
struct AddressField {
  const char* name;
  autofill::FieldType type;
};
constexpr AddressField kAddressFields[] = {
    {"country", autofill::ADDRESS_HOME_COUNTRY},
    {"name", autofill::NAME_FULL},
    {"given-name", autofill::NAME_FIRST},
    {"additional-name", autofill::NAME_MIDDLE},
    {"family-name", autofill::NAME_LAST},
    {"organization", autofill::COMPANY_NAME},
    {"street-address", autofill::ADDRESS_HOME_STREET_ADDRESS},
    {"address-level3", autofill::ADDRESS_HOME_DEPENDENT_LOCALITY},
    {"address-level2", autofill::ADDRESS_HOME_CITY},
    {"address-level1", autofill::ADDRESS_HOME_STATE},
    {"postal-code", autofill::ADDRESS_HOME_ZIP},
    {"email", autofill::EMAIL_ADDRESS},
    {"tel", autofill::PHONE_HOME_WHOLE_NUMBER},
};

// AddressDataManager notifies after all outstanding writes have completed.
// Never read account-sourced contacts or infer deletion during initial load.
class SyncAddresses final : public base::SupportsUserData::Data,
                            public AddressBook::Observer {
 public:
  static SyncAddresses* Get(Profile* profile) {
    auto* manager =
        autofill::PersonalDataManagerFactory::GetForBrowserContext(profile);
    if (!manager)
      return nullptr;
    auto& book = manager->address_data_manager();
    if (!book.IsAutofillProfileEnabled() || !book.has_initial_load_finished() ||
        book.IsAwaitingPendingAddressChanges())
      return nullptr;
    static const char key = 0;
    auto* self = static_cast<SyncAddresses*>(profile->GetUserData(&key));
    if (!self || self->book_.get() != &book) {
      auto observer = std::make_unique<SyncAddresses>(book);
      self = observer.get();
      profile->SetUserData(&key, std::move(observer));
    }
    return self;
  }
  // Whether there may be addresses or cards that aren't here yet.
  static bool Loading(Profile* profile) {
    auto* manager =
        autofill::PersonalDataManagerFactory::GetForBrowserContext(profile);
    return manager &&
           (!manager->IsDataLoaded() ||
            manager->address_data_manager().IsAwaitingPendingAddressChanges());
  }
  explicit SyncAddresses(AddressBook& book) : book_(book.GetWeakPtr()) {
    book_->AddObserver(this);
  }
  ~SyncAddresses() override {
    if (book_)
      book_->RemoveObserver(this);
  }
  void OnAddressDataChanged() override {
    if (!book_->IsAutofillProfileEnabled() ||
        book_->IsAwaitingPendingAddressChanges()) {
      known_.clear();
      return;
    }
    for (const auto& guid : known_) {
      if (!book_->GetProfileByGUID(guid) && !deleting_.contains(guid))
        [removed_ addObject:SysUTF8ToNSString(guid)];
    }
    deleting_.clear();
    known_.clear();
    for (const auto* entry : book_->GetProfilesByRecordType(kLocalAddress))
      known_.insert(entry->guid());
  }
  NSDictionary* Read() {
    NSMutableDictionary* rows = [NSMutableDictionary dictionary];
    known_.clear();
    for (const auto* entry : book_->GetProfilesByRecordType(kLocalAddress)) {
      NSString* key = SysUTF8ToNSString(entry->guid());
      if (!UUID(key))
        continue;
      NSMutableDictionary* row = [NSMutableDictionary dictionary];
      for (auto field : kAddressFields) {
        const auto value = entry->GetRawInfo(field.type);
        if (!value.empty())
          row[SysUTF8ToNSString(field.name)] = base::SysUTF16ToNSString(value);
      }
      if (row.count) {
        rows[key] = row;
        known_.insert(entry->guid());
      }
    }
    NSMutableDictionary* model =
        [@{@"rows" : rows, @"removed" : Copy(removed_)} mutableCopy];
    // Not in the file. It tells the engine which answer was applied here.
    if (number_)
      model[@"number"] = number_;
    return model;
  }
  void Apply(NSDictionary* before, NSDictionary* action) {
    if ([action[@"part"] isEqual:@"observedAddresses"]) {
      [removed_ removeObjectsInArray:before[@"removed"]];
      return;
    }
    NSDictionary* now = Read()[@"rows"];
    number_ = action[@"number"];
    for (NSString* key in action[@"rows"]) {
      // One that the person has changed since the snapshot stays.
      if (!UUID(key) || (now[key] != before[@"rows"][key] &&
                         ![now[key] isEqual:before[@"rows"][key]]))
        continue;
      const auto guid = SysNSStringToUTF8(key);
      const auto* current = book_->GetProfileByGUID(guid);
      if (current && current->record_type() != kLocalAddress)
        continue;
      id row = action[@"rows"][key];
      if (row == NSNull.null) {
        if (current) {
          deleting_.insert(guid);
          book_->RemoveProfile(guid);
        }
        continue;
      }
      if (![row isKindOfClass:NSDictionary.class] || ![row count])
        continue;
      NSString* country = row[@"country"];
      if (country &&
          (![country isKindOfClass:NSString.class] || country.length != 2))
        continue;
      // The row is the complete record. Rebuild the derived address tree
      // rather than combining its old structured children with a new parent.
      AddressEntry next(
          guid, kLocalAddress,
          autofill::AddressCountryCode(SysNSStringToUTF8(country ?: @"")));
      if (current) {
        next.usage_history() = current->usage_history();
        next.set_language_code(current->language_code());
        next.set_profile_label(current->profile_label());
      }
      bool valid = true;
      for (auto field : kAddressFields) {
        NSString* name = SysUTF8ToNSString(field.name);
        NSString* text = row[name] ?: @"";
        if (![text isKindOfClass:NSString.class] || text.length > 4096) {
          valid = false;
          break;
        }
        if (text.length)
          next.SetRawInfo(field.type, base::SysNSStringToUTF16(text));
      }
      if (!valid)
        continue;
      // Derives the parts that are missing. It returns false whenever the full
      // name and its parts are both given, which is no failure here.
      next.FinalizeAfterImport();
      if (current)
        book_->UpdateProfile(next);
      else
        book_->AddProfile(next);
    }
  }

 private:
  base::WeakPtr<AddressBook> book_;
  std::set<std::string> known_;
  std::set<std::string> deleting_;
  NSNumber* __strong number_ = nil;
  NSMutableOrderedSet* __strong removed_ = [NSMutableOrderedSet orderedSet];
};
}  // namespace
