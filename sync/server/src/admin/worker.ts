import { checkAccess } from "./access.ts";
import { dashboard } from "./dashboard.ts";

export default dashboard((request, env) => checkAccess(request, env));
