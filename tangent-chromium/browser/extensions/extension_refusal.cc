// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/extension_refusal.h"

#include <utility>

#include "base/functional/bind.h"
#include "base/json/json_writer.h"
#include "base/location.h"
#include "base/path_service.h"
#include "base/task/sequenced_task_runner.h"
#include "base/values.h"
#include "base/version_info/version_info.h"
#include "chrome/common/chrome_paths.h"
#include "extensions/browser/extension_function.h"
#include "extensions/common/extension.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"

namespace tangent {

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
  // What the extension sent, as sent: a refusal comes from a dispatched call,
  // whose args the dispatcher set before running it. GPUI reduces them before
  // anything is shown or saved.
  fact.arguments_json =
      base::WriteJson(base::Value(function.GetOriginalArgs().Clone()))
          .value_or("[]");
  fact.tangent_version = std::string(version_info::GetVersionNumber());
  base::PathService::Get(chrome::DIR_USER_DATA, &fact.user_data_dir);
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&TangentBrowserView::ReportExtensionRefusal,
                                std::move(fact)));
}

}  // namespace tangent
