// Copyright 2026 The Tangent Authors
// Private account transport only. No UI snapshot, command, debug endpoint or
// test snapshot can request these records. Store observers run on the UI
// sequence, are owned by the account and retire before each profile pin.
namespace {
using base::SysNSStringToUTF16;
using base::SysUTF16ToNSString;
using LoginStore = password_manager::PasswordStoreInterface;
using Login = password_manager::StoredCredential;
using Payments = autofill::PaymentsDataManager;

bool PasswordPolicy(Profile* profile) {
  const auto* pref = profile->GetPrefs()->FindPreference(
      password_manager::prefs::kCredentialsEnableService);
  return pref && (!pref->IsManaged() || pref->GetValue()->GetBool());
}

NSString* LoginName(const Login& login) {
  if (login.IsUsingAccountStore() ||
      login.scheme != password_manager::PasswordForm::Scheme::kHtml ||
      login.federation_origin.IsValid() || !login.url.SchemeIs("https") ||
      login.url.has_username() || login.url.has_password() ||
      login.signon_realm != url::Origin::Create(login.url).GetURL().spec())
    return nil;
  return [@[
    SysUTF8ToNSString(login.signon_realm), SysUTF8ToNSString(login.url.spec()),
    SysUTF16ToNSString(login.username_value),
    SysUTF16ToNSString(login.username_element),
    SysUTF16ToNSString(login.password_element)
  ] componentsJoinedByString:@"\n"];
}

class AccountPasswords final : public password_manager::PasswordStoreConsumer,
                               public LoginStore::Observer {
 public:
  explicit AccountPasswords(Profile* profile);
  ~AccountPasswords() override;

  void Read(NSMutableDictionary* model) {
    if (!store_ ||
        store_->GetError() != password_manager::ActionableError::kNoError)
      return;
    if (!ready_) {
      if (dirty_ && !reading_) {
        dirty_ = false;
        reading_ = true;
        store_->GetAllLogins(weak_.GetWeakPtr());
      }
      return;
    }
    read_ = true;
    NSMutableDictionary* rows = [NSMutableDictionary dictionary];
    for (const auto& [id, login] : entries_) {
      known_.insert(id);
      auto* key = SysUTF8ToNSString(id);
      NSArray* parts = [key componentsSeparatedByString:@"\n"];
      if (parts.count != 5)
        continue;
      NSMutableDictionary* row = [@{
        @"realm" : parts[0],
        @"url" : parts[1],
        @"user" : parts[2],
        @"user_field" : parts[3],
        @"password_field" : parts[4]
      } mutableCopy];
      if (login.blocked_by_user)
        row[@"never"] = @YES;
      else
        row[@"password"] = SysUTF16ToNSString(login.password_value.value());
      auto note = login.GetPasswordNote();
      if (!note.empty())
        row[@"note"] = SysUTF16ToNSString(note);
      if (login.date_created > base::Time::UnixEpoch())
        row[@"added"] =
            @((login.date_created - base::Time::UnixEpoch()).InMilliseconds());
      rows[key] = row;
    }
    model[@"password"] = @{
      @"rows" : rows,
      @"removed" : Copy(removed_),
      @"version" : @(version_)
    };
  }

  // Whether sync has seen everything that's in the store now.
  bool Seen() const { return !store_ || (!dirty_ && !reading_ && !ready_); }

  void Apply(NSDictionary* model, NSDictionary* reply) {
    NSDictionary* before = model[@"password"];
    if ([reply[@"refresh"][@"password"] boolValue])
      dirty_ = true;
    const bool observed = before && [reply[@"observed"][@"password"] boolValue];
    if (observed) {
      // Also if something changed since then. Reported twice, it could be taken
      // for the removal of one that has arrived in between.
      [removed_ removeObjectsInArray:before[@"removed"]];
      known_.clear();
      for (NSString* name in before[@"rows"])
        known_.insert(SysNSStringToUTF8(name));
    }
    if (!before || !ready_ ||
        [before[@"version"] unsignedLongLongValue] != version_)
      return;
    ready_ = false;
    if (!observed ||
        store_->GetError() != password_manager::ActionableError::kNoError) {
      dirty_ = true;
      entries_.clear();
      return;
    }
    NSDictionary* edits = reply[@"write"][@"password"];
    for (NSString* name in edits) {
      dirty_ = true;
      auto it = entries_.find(SysNSStringToUTF8(name));
      bool update = it != entries_.end();
      if (edits[name] == NSNull.null) {
        if (update) {
          removing_.insert(it->first);
          store_->RemoveLogin(FROM_HERE, it->second);
        }
        continue;
      }
      NSDictionary* v = edits[name];
      Login login = update ? std::move(it->second) : Login();
      login.url = GURL(SysNSStringToUTF8(v[@"url"]));
      login.signon_realm = SysNSStringToUTF8(v[@"realm"]);
      login.username_value = SysNSStringToUTF16(v[@"user"]);
      login.username_element = SysNSStringToUTF16(v[@"user_field"]);
      login.password_element = SysNSStringToUTF16(v[@"password_field"]);
      if (![LoginName(login) isEqual:name])
        continue;
      login.blocked_by_user = [v[@"never"] boolValue];
      login.password_value = password_manager::PasswordString(
          SysNSStringToUTF16(v[@"password"] ?: @""));
      login.SetPasswordNote(SysNSStringToUTF16(v[@"note"] ?: @""));
      login.date_created = base::Time::UnixEpoch() +
                           base::Milliseconds([v[@"added"] longLongValue]);
      login.date_password_modified = base::Time::Now();
      known_.insert(SysNSStringToUTF8(name));
      if (update)
        store_->UpdateLogin(std::move(login));
      else
        store_->AddLogin(std::move(login));
    }
    entries_.clear();
  }

 private:
  void OnGetPasswordStoreResultsOrErrorFrom(
      LoginStore* store,
      base::expected<std::vector<Login>,
                     password_manager::PasswordStoreBackendError> result)
      override;
  void Invalidate() {
    ++version_;
    dirty_ = true;
    ready_ = false;
    entries_.clear();
  }
  void OnLoginsRetained(LoginStore*, const std::vector<Login>&) override;
  void OnLoginsChanged(
      LoginStore*,
      const password_manager::PasswordStoreChangeList& changes) override;
  scoped_refptr<LoginStore> store_;
  std::map<std::string, Login> entries_;
  // Removed by anyone but sync, of those that sync may know. One that came and
  // went without it isn't the one that has meanwhile arrived.
  NSMutableOrderedSet* removed_ = [NSMutableOrderedSet orderedSet];
  std::set<std::string> removing_, known_;
  uint64_t version_ = 0;
  bool ready_ = false, reading_ = false, dirty_ = true, read_ = false;
  base::WeakPtrFactory<AccountPasswords> weak_{this};
};

AccountPasswords::AccountPasswords(Profile* profile)
    : store_(ProfilePasswordStoreFactory::GetForProfile(
          profile,
          ServiceAccessType::EXPLICIT_ACCESS)) {
  if (store_)
    store_->AddObserver(this);
}

AccountPasswords::~AccountPasswords() {
  if (store_)
    store_->RemoveObserver(this);
}

void AccountPasswords::OnGetPasswordStoreResultsOrErrorFrom(
    LoginStore* store,
    base::expected<std::vector<Login>,
                   password_manager::PasswordStoreBackendError> result) {
  reading_ = false;
  if (!result || dirty_) {
    dirty_ = true;
    return;
  }
  entries_.clear();
  for (auto& row : *result) {
    if (NSString* name = LoginName(row))
      entries_.emplace(SysNSStringToUTF8(name), std::move(row));
  }
  ready_ = true;
}

void AccountPasswords::OnLoginsRetained(LoginStore*,
                                        const std::vector<Login>&) {
  Invalidate();
}

void AccountPasswords::OnLoginsChanged(
    LoginStore*,
    const password_manager::PasswordStoreChangeList& changes) {
  Invalidate();
  for (const auto& change : changes) {
    if (auto* name = LoginName(change.credential())) {
      const auto id = SysNSStringToUTF8(name);
      const bool own = removing_.erase(id);
      if (change.type() != password_manager::PasswordStoreChange::REMOVE)
        [removed_ removeObject:name];
      else if (!own && (!read_ || known_.contains(id)))
        [removed_ addObject:name];
    }
  }
}

class AccountPayments final : public Payments::Observer {
 public:
  explicit AccountPayments(Payments& owner);
  ~AccountPayments() override;
  void OnPaymentsDataChanged() override;
  bool Ready() const {
    return owner_ && owner_->IsAutofillPaymentMethodsEnabled() &&
           !owner_->HasPendingPaymentQueries();
  }

  bool Seen() const {
    return !owner_ || !owner_->IsAutofillPaymentMethodsEnabled() ||
           (Ready() && !dirty_);
  }

  void Read(NSMutableDictionary* model) {
    if (!dirty_ || !Ready())
      return;
    cards_.clear();
    ibans_.clear();
    NSMutableDictionary* cards = [NSMutableDictionary dictionary];
    for (const auto* card : owner_->GetLocalCreditCards()) {
      NSString* id = SysUTF8ToNSString(card->guid());
      if (!LocalPaymentId(id))
        continue;
      cards_.insert(card->guid());
      [removed_cards_ removeObject:id];
      auto number = card->number();
      std::erase(number, u' ');
      std::erase(number, u'-');
      NSMutableDictionary* row = [@{
        @"number" : SysUTF16ToNSString(number),
        @"month" : @(card->expiration_month()),
        @"year" : @(card->expiration_year())
      } mutableCopy];
      auto holder = card->GetRawInfo(autofill::CREDIT_CARD_NAME_FULL);
      if (!holder.empty())
        row[@"holder"] = SysUTF16ToNSString(holder);
      if (!card->nickname().empty())
        row[@"nickname"] = SysUTF16ToNSString(card->nickname());
      NSString* address = SysUTF8ToNSString(card->billing_address_id());
      if (LocalPaymentId(address))
        row[@"address"] = address;
      cards[id] = row;
    }
    NSMutableDictionary* ibans = [NSMutableDictionary dictionary];
    for (const auto* iban : owner_->GetLocalIbans()) {
      NSString* id = SysUTF8ToNSString(iban->guid());
      if (!LocalPaymentId(id))
        continue;
      ibans_.insert(iban->guid());
      [removed_ibans_ removeObject:id];
      auto value = iban->value();
      std::erase(value, u' ');
      NSMutableDictionary* row =
          [@{@"iban" : SysUTF16ToNSString(value)} mutableCopy];
      if (!iban->nickname().empty())
        row[@"nickname"] = SysUTF16ToNSString(iban->nickname());
      ibans[id] = row;
    }
    model[@"card"] = @{
      @"rows" : cards,
      @"removed" : Copy(removed_cards_),
      @"version" : @(version_)
    };
    model[@"iban"] = @{
      @"rows" : ibans,
      @"removed" : Copy(removed_ibans_),
      @"ids" : [iban_ids_ copy]
    };
  }
  void Apply(NSDictionary* before, NSDictionary* reply) {
    if (reply[@"refresh"][@"card"] || reply[@"refresh"][@"iban"])
      dirty_ = true;
    // As for passwords.
    if (before[@"card"] && reply[@"observed"][@"card"])
      [removed_cards_ removeObjectsInArray:before[@"card"][@"removed"]];
    if (before[@"iban"] && reply[@"observed"][@"iban"]) {
      [removed_ibans_ removeObjectsInArray:before[@"iban"][@"removed"]];
      [iban_ids_ removeObjectsForKeys:[before[@"iban"][@"ids"] allKeys]];
    }
    if (!before[@"card"] || !Ready() ||
        [before[@"card"][@"version"] unsignedLongLongValue] != version_)
      return;
    NSDictionary* writes = reply[@"write"];
    dirty_ = !reply[@"observed"][@"card"] || !reply[@"observed"][@"iban"] ||
             writes[@"card"] || writes[@"iban"] || reply[@"refresh"][@"card"] ||
             reply[@"refresh"][@"iban"];
    for (NSString* key in writes[@"card"]) {
      const auto id = SysNSStringToUTF8(key);
      auto* existing = owner_->GetCreditCardByGUID(id);
      if (!LocalPaymentId(key) || (existing && !cards_.contains(id)) ||
          owner_->GetIbanByGUID(id))
        continue;
      removing_.erase(id);
      if (writes[@"card"][key] == NSNull.null) {
        if (existing) {
          removing_.insert(id);
          owner_->RemoveByGUID(id);
        }
        continue;
      }
      NSDictionary* v = writes[@"card"][key];
      autofill::CreditCard card =
          existing ? *existing : autofill::CreditCard(id);
      card.SetNumber(SysNSStringToUTF16(v[@"number"]));
      card.SetExpirationMonth([v[@"month"] intValue]);
      card.SetExpirationYear([v[@"year"] intValue]);
      card.SetRawInfo(autofill::CREDIT_CARD_NAME_FULL,
                      SysNSStringToUTF16(v[@"holder"] ?: @""));
      card.SetNickname(SysNSStringToUTF16(v[@"nickname"] ?: @""));
      card.set_billing_address_id(SysNSStringToUTF8(v[@"address"] ?: @""));
      if (existing) {
        owner_->UpdateCreditCard(card);
      } else {
        adding_.insert(id);
        owner_->AddCreditCard(card);
      }
    }
    for (NSString* key in writes[@"iban"]) {
      const auto id = SysNSStringToUTF8(key);
      auto* existing = owner_->GetIbanByGUID(id);
      if (!LocalPaymentId(key) || (existing && !ibans_.contains(id)) ||
          owner_->GetCreditCardByGUID(id))
        continue;
      removing_.erase(id);
      if (writes[@"iban"][key] == NSNull.null) {
        if (existing) {
          removing_.insert(id);
          owner_->RemoveByGUID(id);
        }
        continue;
      }
      NSDictionary* v = writes[@"iban"][key];
      auto number = SysNSStringToUTF16(v[@"iban"]);
      if (!autofill::Iban::IsValid(number))
        continue;
      autofill::Iban iban = existing ? *existing : autofill::Iban();
      iban.set_value(number);
      iban.set_nickname(SysNSStringToUTF16(v[@"nickname"] ?: @""));
      if (existing) {
        owner_->UpdateIban(iban);
        continue;
      }
      // It gets another ID here.
      const auto added = owner_->AddAsLocalIban(std::move(iban));
      if (!added.empty()) {
        adding_.insert(added);
        iban_ids_[SysUTF8ToNSString(added)] = key;
      }
    }
  }

 private:
  base::WeakPtr<Payments> owner_;
  bool dirty_ = true;
  uint64_t version_ = 0;
  // Those that sync may know, and those that it added but that aren't here yet.
  std::set<std::string> cards_, ibans_, adding_;
  // As for passwords.
  std::set<std::string> removing_;
  NSMutableDictionary* iban_ids_ = [NSMutableDictionary dictionary];
  NSMutableOrderedSet* removed_cards_ = [NSMutableOrderedSet orderedSet];
  NSMutableOrderedSet* removed_ibans_ = [NSMutableOrderedSet orderedSet];
};

AccountPayments::AccountPayments(Payments& owner) : owner_(owner.GetWeakPtr()) {
  owner_->AddObserver(this);
}

AccountPayments::~AccountPayments() {
  if (owner_)
    owner_->RemoveObserver(this);
}

void AccountPayments::OnPaymentsDataChanged() {
  dirty_ = true;
  ++version_;
  if (!Ready()) {
    cards_.clear();
    ibans_.clear();
    return;
  }
  std::erase_if(adding_, [&](const auto& id) {
    const bool card = owner_->GetCreditCardByGUID(id);
    const bool here = card || owner_->GetIbanByGUID(id);
    if (here)
      (card ? cards_ : ibans_).insert(id);
    return here;
  });
  auto gone = [&](const std::string& id, bool there, NSMutableOrderedSet* to) {
    if (!there && !removing_.erase(id))
      [to addObject:SysUTF8ToNSString(id)];
    return !there;
  };
  std::erase_if(cards_, [&](const auto& id) {
    return gone(id, owner_->GetCreditCardByGUID(id), removed_cards_);
  });
  std::erase_if(ibans_, [&](const auto& id) {
    return gone(id, owner_->GetIbanByGUID(id), removed_ibans_);
  });
}
}  // namespace
