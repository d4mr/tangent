// Copyright 2026 The Tangent Authors
namespace {
using FormBackend = autofill::AutofillWebDataBackend;
using FormService = autofill::AutofillWebDataService;
using FormKey = autofill::AutocompleteKey;

// Read only the contact fields in Chromium's existing suggestion store. No
// renderer input, label-sensitive table, password or payment store
// participates.
bool ContactField(std::u16string_view field) {
  constexpr std::u16string_view fields[] = {
      u"name",           u"given-name",   u"family-name", u"first_name",
      u"last_name",      u"organization", u"company",     u"city",
      u"state",          u"country",      u"postal-code", u"zip",
      u"street-address", u"address",      u"email",       u"tel",
      u"phone"};
  return std::ranges::contains(fields, field);
}
NSString* Suggestion(const FormKey& key) {
  if (!ContactField(key.name()) || key.value().empty() ||
      key.value().size() > 1024 ||
      key.value().find_first_of(u"\n\r") != std::u16string::npos)
    return nil;
  return base::SysUTF16ToNSString(key.name() + u"\n" + key.value());
}

// The observer and its removal log live with the web database on its own
// sequence. An expiration or a failed read never sends a deletion.
class FormObserver final
    : public base::SupportsUserData::Data,
      public autofill::AutofillWebDataServiceObserverOnDBSequence {
 public:
  static FormObserver* Get(FormService& service,
                           FormBackend& backend,
                           base::RepeatingClosure changed) {
    static const char key = 0;
    auto& data = service.GetDBUserData();
    auto* self = static_cast<FormObserver*>(data.GetUserData(&key));
    if (!self) {
      auto observer =
          std::make_unique<FormObserver>(backend, std::move(changed));
      self = observer.get();
      data.SetUserData(&key, std::move(observer));
    }
    return self;
  }
  FormObserver(FormBackend& backend, base::RepeatingClosure changed)
      : changed_(std::move(changed)) {
    watch_.Observe(&backend);
  }
  void AutocompleteEntriesChanged(
      const autofill::AutocompleteChangeList& changes) override {
    for (const auto& change : changes) {
      if (auto* key = Suggestion(change.key())) {
        if (change.type() == autofill::AutocompleteChange::REMOVE)
          [removed_ addObject:key];
        else
          [removed_ removeObject:key];
      }
    }
    changed_.Run();
  }
  NSDictionary* Read(autofill::AutocompleteTable& table) {
    std::vector<autofill::AutocompleteEntry> entries;
    if (!table.GetAllAutocompleteEntries(&entries))
      return nil;
    NSMutableDictionary* rows = [NSMutableDictionary dictionary];
    for (const auto& entry : entries) {
      if (auto* key = Suggestion(entry.key()))
        rows[key] = @((entry.date_last_used() - base::Time::UnixEpoch())
                          .InMilliseconds());
    }
    return @{@"rows" : rows, @"removed" : Copy(removed_)};
  }
  void Reconcile(FormBackend& backend,
                 autofill::AutocompleteTable& table,
                 NSDictionary* before,
                 NSDictionary* action) {
    if (![Read(table) isEqual:before])
      return;
    [removed_ removeObjectsInArray:before[@"removed"]];
    if (![action[@"set"] count] && ![action[@"remove"] count])
      return;
    auto transaction = backend.GetDatabase()->AcquireTransaction();
    std::vector<autofill::AutocompleteEntry> additions;
    auto parse = [](NSString* name) -> std::optional<FormKey> {
      auto* parts = [name componentsSeparatedByString:@"\n"];
      if (parts.count != 2)
        return std::nullopt;
      FormKey key(base::SysNSStringToUTF16(parts[0]),
                  base::SysNSStringToUTF16(parts[1]));
      return [Suggestion(key) isEqual:name] ? std::optional(key) : std::nullopt;
    };
    for (NSString* name in action[@"remove"]) {
      if (auto key = parse(name); key && before[@"rows"][name])
        table.RemoveFormElement(key->name(), key->value());
    }
    for (NSString* name in action[@"set"]) {
      auto key = parse(name);
      if (!key)
        continue;
      auto used = base::Time::FromMillisecondsSinceUnixEpoch(
          [action[@"set"][name] longLongValue]);
      if (used > base::Time::Now() ||
          used < base::Time::Now() - base::Days(400))
        continue;
      auto previous = table.GetAutocompleteEntry(key->name(), key->value());
      if (previous && previous->date_last_used() >= used)
        continue;
      additions.emplace_back(*key, previous ? previous->date_created() : used,
                             used);
    }
    if (!additions.empty())
      table.UpdateAutocompleteEntries(additions);
    backend.CommitChanges();
    if (transaction)
      transaction->Commit();
  }

 private:
  base::ScopedObservation<FormBackend,
                          autofill::AutofillWebDataServiceObserverOnDBSequence>
      watch_{this};
  const base::RepeatingClosure changed_;
  NSMutableOrderedSet* __strong removed_ = [NSMutableOrderedSet orderedSet];
};

class SyncForms final : public base::SupportsUserData::Data {
 public:
  static SyncForms* Get(Profile* profile) {
    auto* pref =
        profile->GetPrefs()->FindPreference("autofill.profile_enabled");
    if (!pref || !pref->IsUserModifiable() || !pref->GetValue()->GetBool())
      return nullptr;
    static const char key = 0;
    auto* self = static_cast<SyncForms*>(profile->GetUserData(&key));
    if (!self) {
      auto service = WebDataServiceFactory::GetAutofillWebDataForProfile(
          profile, ServiceAccessType::IMPLICIT_ACCESS);
      if (!service)
        return nullptr;
      auto model = std::make_unique<SyncForms>(std::move(service));
      self = model.get();
      profile->SetUserData(&key, std::move(model));
    }
    return self;
  }
  explicit SyncForms(scoped_refptr<FormService> service)
      : service_(std::move(service)) {}
  NSDictionary* Read() {
    if (!busy_ && !model_ && base::TimeTicks::Now() >= next_)
      Fetch(nil, nil);
    return busy_ ? nil : (model_ ?: @{});
  }
  void Apply(NSDictionary* action) {
    if (!busy_ && (model_ || [action[@"refresh"] boolValue]))
      Fetch(model_, action);
  }
  void Observed() {
    if (!busy_)
      model_ = nil;
  }

 private:
  void Fetch(NSDictionary* before, NSDictionary* action) {
    busy_ = true;
    model_ = nil;
    service_->GetAutofillBackend(base::BindOnce(
        [](scoped_refptr<FormService> service, NSDictionary* before,
           NSDictionary* action, base::RepeatingClosure changed,
           base::OnceCallback<void(NSDictionary*)> reply,
           FormBackend* backend) {
          @autoreleasepool {
            auto* db = backend ? backend->GetDatabase() : nullptr;
            auto* table =
                db ? autofill::AutocompleteTable::FromWebDatabase(db) : nullptr;
            if (!table) {
              std::move(reply).Run(nil);
              return;
            }
            auto* observer =
                FormObserver::Get(*service, *backend, std::move(changed));
            if (before)
              observer->Reconcile(*backend, *table, before, action);
            std::move(reply).Run(observer->Read(*table));
          }
        },
        service_, before, action,
        base::BindPostTaskToCurrentDefault(
            base::BindRepeating(&SyncForms::Changed, weak_.GetWeakPtr())),
        base::BindPostTaskToCurrentDefault(
            base::BindOnce(&SyncForms::Loaded, weak_.GetWeakPtr()))));
  }
  // The database is read again soon, but not for every field of a form.
  void Changed() {
    next_ = std::min(next_, base::TimeTicks::Now() + base::Seconds(2));
  }
  void Loaded(NSDictionary* model) {
    busy_ = false;
    model_ = model;
    next_ = base::TimeTicks::Now() + base::Minutes(2);
  }
  scoped_refptr<FormService> service_;
  bool busy_ = false;
  NSDictionary* __strong model_ = nil;
  base::TimeTicks next_;
  base::WeakPtrFactory<SyncForms> weak_{this};
};
}  // namespace
