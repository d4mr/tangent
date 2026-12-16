/*******************************************************************************

    uBlock Origin - Tangent Browser integration hook
    Original uBlock Origin Copyright (C) 2014-present Raymond Hill
    Modifications Copyright (C) 2026 The Tangent Authors (modified 2026-12-16)

    Licensed under the GNU General Public License v3.0 or later.
    See LICENSE.txt and TANGENT-MODIFICATIONS.txt.

*/

// Tangent (modified 2026-12-16): enable CNAME uncloaking, pre-request IP
// resolution, and startup request suspension when browser.dns.resolve and
// Promise-returning blocking webRequest listeners are exposed by the browser.
if (
    typeof browser.dns?.resolve === 'function' &&
    browser.webRequest?.onBeforeRequest?.supportsBlockingPromises === true
) {
    vAPI.Net = enableChromiumDNS(vAPI.Net);
}
