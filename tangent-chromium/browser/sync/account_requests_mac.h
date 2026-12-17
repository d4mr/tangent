// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_ACCOUNT_REQUESTS_MAC_H_
#define TANGENT_BROWSER_SYNC_ACCOUNT_REQUESTS_MAC_H_

#import <Foundation/Foundation.h>

namespace tangent::account {
NSArray* ParseExceptions(NSString* sites);
// Only the account coordinator supplies the authorized choices at startup.
NSDictionary* Request(NSDictionary* input);
NSDictionary* StartAccount(NSDictionary* request, NSDictionary* owner);
}  // namespace tangent::account
#endif  // TANGENT_BROWSER_SYNC_ACCOUNT_REQUESTS_MAC_H_
