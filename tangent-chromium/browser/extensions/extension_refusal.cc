// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/extension_refusal.h"

#include <utility>

#include "base/functional/bind.h"
#include "base/json/json_writer.h"
#include "base/location.h"
#include "base/path_service.h"
#include "base/task/sequenced_task_runner.h"
#include "base/version_info/version_info.h"
#include "chrome/common/chrome_paths.h"
#include "extensions/browser/extension_function.h"
#include "extensions/common/extension.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace tangent {
namespace {

base::Value WithOrigins(const base::Value& value) {
  switch (value.type()) {
    case base::Value::Type::STRING: {
      const GURL url(value.GetString());
      if (url.is_valid() && url.has_host()) {
        return base::Value(url::Origin::Create(url).Serialize());
      }
      return value.Clone();
    }
    case base::Value::Type::LIST: {
      base::ListValue list;
      for (const base::Value& item : value.GetList()) {
        list.Append(WithOrigins(item));
      }
      return base::Value(std::move(list));
    }
    case base::Value::Type::DICT: {
      base::DictValue dict;
      for (const auto [key, item] : value.GetDict()) {
        dict.Set(key, WithOrigins(item));
      }
      return base::Value(std::move(dict));
    }
    default:
      return value.Clone();
  }
}

}  // namespace

std::string ArgumentsWithOrigins(const base::ListValue& arguments) {
  return base::WriteJson(WithOrigins(base::Value(arguments.Clone())))
      .value_or("[]");
}

void ReportExtensionRefusal(const ExtensionFunction& function,
                            ExtensionRefusalKind kind) {
  const extensions::Extension* extension = function.extension();
  if (!extension) {
    return;
  }
  ExtensionRefusalFact fact;
  fact.kind = kind;
  fact.extension_id = extension->id();
  fact.extension_name = extension->name();
  fact.extension_version = extension->VersionString();
  fact.api = function.name() ? function.name() : "";
  // What the extension sent: a refusal comes from a dispatched call, whose
  // args the dispatcher set before running it.
  fact.arguments_json = ArgumentsWithOrigins(function.GetOriginalArgs());
  fact.tangent_version = std::string(version_info::GetVersionNumber());
  base::PathService::Get(chrome::DIR_USER_DATA, &fact.user_data_dir);
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&TangentBrowserView::ReportExtensionRefusal,
                                std::move(fact)));
}

}  // namespace tangent
