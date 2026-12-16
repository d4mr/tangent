// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_COMMON_UBLOCK_CONSTANTS_H_
#define TANGENT_COMMON_UBLOCK_CONSTANTS_H_

namespace tangent {

// Official gorhill/uBlock Chromium MV2 extension ID (derived from gorhill's
// CRX3 RSA public key embedded in the component manifest's "key" field).
inline constexpr char kTangentUBlockOriginExtensionId[] =
    "fkgkibajhfbepljeaefdnfnegdcjomkh";

}  // namespace tangent

#endif  // TANGENT_COMMON_UBLOCK_CONSTANTS_H_
