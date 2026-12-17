// Copyright 2026 The Tangent Authors
// Private account transport only. No UI snapshot, command, debug endpoint or
// test snapshot can request these records. Store observers run on the UI
// sequence, are owned by the account and retire before each profile pin.
namespace {
using base::SysNSStringToUTF16;
using base::SysUTF16ToNSString;
using Payments = autofill::PaymentsDataManager;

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
