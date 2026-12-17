// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_ACCOUNT_REQUESTS_MAC_H_
#define TANGENT_BROWSER_SYNC_ACCOUNT_REQUESTS_MAC_H_

#import <Foundation/Foundation.h>

namespace tangent::account {
// Private serial account queue only. The second channel supplies the
// authenticated account’s choices and the local payment and cookie models.
NSDictionary* Request(NSDictionary* input);
NSDictionary* ProtectedRequest(NSDictionary* request,
                               NSDictionary* owner,
                               NSDictionary* __strong* effects);
}  // namespace tangent::account
#endif  // TANGENT_BROWSER_SYNC_ACCOUNT_REQUESTS_MAC_H_
