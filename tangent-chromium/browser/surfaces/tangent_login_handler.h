// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_LOGIN_HANDLER_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_LOGIN_HANDLER_H_

#include <memory>

#include "base/functional/callback.h"
#include "content/public/browser/login_delegate.h"

class LoginHandler;

namespace content {
class WebContents;
}

namespace net {
class AuthChallengeInfo;
}

namespace tangent::surfaces {

using StockLoginHandler = base::OnceCallback<std::unique_ptr<LoginHandler>(
    const net::AuthChallengeInfo&,
    content::WebContents*,
    content::LoginDelegate::LoginAuthRequiredCallback)>;

// LoginHandler::Create, Tangent's way (the Chromium patch routes the stock factory
// here). Every HTTP auth challenge, server or proxy, is published as an owned
// surface on its tab. LoginHandler keeps every decision: the password
// manager's lookup and save, cancelling sibling prompts for the same realm,
// and what an answer does to the request. The adapter publishes the challenge
// as facts and maps the user's answer onto SetAuth / CancelAuth.
//
// `stock` builds Chromium's dialog. It is used only for Chrome App windows,
// which are not Tangent tabs.
std::unique_ptr<LoginHandler> CreateLoginHandler(
    StockLoginHandler stock,
    const net::AuthChallengeInfo& auth_info,
    content::WebContents* web_contents,
    content::LoginDelegate::LoginAuthRequiredCallback auth_required_callback);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_LOGIN_HANDLER_H_
