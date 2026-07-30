/**
 * Validate the JSON-Schema subset used by release/manifest.schema.json.
 *
 * This module is the shared validity gateway for both the offline publication
 * gate and the serving Worker. Rules required for a manifest to be safe to
 * serve belong here; publication-only policy remains in the offline gate.
 */
export function validateSchema(value, schema, path = "$") {
  const problems = [];
  const problem = (message) => problems.push(`${path}: ${message}`);

  if ("const" in schema && value !== schema.const) {
    problem(`must equal ${JSON.stringify(schema.const)}`);
  }
  if (
    Array.isArray(schema.enum) &&
    !schema.enum.some((candidate) => candidate === value)
  ) {
    problem(`must be one of ${schema.enum.map(JSON.stringify).join(", ")}`);
  }

  if (schema.type !== undefined && !matchesType(value, schema.type)) {
    problem(`must be ${schema.type}`);
    return problems;
  }

  if (schema.type === "object") {
    const object = value;
    for (const required of schema.required ?? []) {
      if (!Object.hasOwn(object, required)) {
        problems.push(`${path}.${required}: is required`);
      }
    }
    const properties = schema.properties ?? {};
    for (const [name, child] of Object.entries(object)) {
      const childSchema = properties[name];
      if (childSchema === undefined) {
        if (schema.additionalProperties === false) {
          problems.push(`${path}.${name}: additional property is not allowed`);
        }
        continue;
      }
      problems.push(...validateSchema(child, childSchema, `${path}.${name}`));
    }
  }

  if (schema.type === "array") {
    if (schema.minItems !== undefined && value.length < schema.minItems) {
      problem(`must contain at least ${schema.minItems} item(s)`);
    }
    if (schema.items !== undefined) {
      value.forEach((item, index) => {
        problems.push(...validateSchema(item, schema.items, `${path}[${index}]`));
      });
    }
  }

  if (schema.type === "string") {
    if (schema.minLength !== undefined && value.length < schema.minLength) {
      problem(`must contain at least ${schema.minLength} character(s)`);
    }
    if (schema.pattern !== undefined && !new RegExp(schema.pattern).test(value)) {
      problem(`must match ${schema.pattern}`);
    }
    if (schema.format === "date-time" && !isRfc3339DateTime(value)) {
      problem("must be an RFC 3339 date-time");
    }
    if (schema.format === "uri" && !isAbsoluteUri(value)) {
      problem("must be an absolute URI");
    }
  }

  if (typeof value === "number") {
    if (schema.minimum !== undefined && value < schema.minimum) {
      problem(`must be at least ${schema.minimum}`);
    }
    if (schema.maximum !== undefined && value > schema.maximum) {
      problem(`must be at most ${schema.maximum}`);
    }
  }

  // JSON Schema cannot express every cross-field release invariant. This
  // module validates only release manifests, so the root call is the sole
  // shared serve-safety gateway used by both the offline checker and Worker.
  // Direct KV writers therefore cannot bypass these rules.
  if (path === "$" && problems.length === 0) {
    problems.push(...validateReleaseSafety(value));
  }

  return problems;
}

function validateReleaseSafety(manifest) {
  const problems = [];

  if (
    Object.hasOwn(manifest, "minimum") &&
    compareVersions(manifest.minimum, manifest.current) > 0
  ) {
    problems.push(
      `$.minimum: ${manifest.minimum} is above current ${manifest.current}; ` +
      "every install would be unsupported with nothing newer to move to",
    );
  }

  if (
    manifest.halted === true &&
    (
      typeof manifest.halted_reason !== "string" ||
      manifest.halted_reason.trim().length === 0
    )
  ) {
    problems.push(
      "$.halted_reason: is required and must be non-empty when halted is true",
    );
  }

  if (manifest.rollout?.fraction === 0) {
    problems.push(
      "$.rollout.fraction: must be above 0; use halted for an intentional stop",
    );
  }

  const architectures = new Set();
  manifest.artifacts.forEach((artifact, index) => {
    if (architectures.has(artifact.arch)) {
      problems.push(
        `$.artifacts[${index}].arch: duplicate architecture ${artifact.arch}`,
      );
    }
    architectures.add(artifact.arch);

    const protocol = new URL(artifact.url).protocol;
    if (protocol !== "https:" && protocol !== "http:") {
      problems.push(
        `$.artifacts[${index}].url: protocol must be https: or http:`,
      );
    }
  });

  return problems;
}

function compareVersions(left, right) {
  const leftParts = left.split(".").map(BigInt);
  const rightParts = right.split(".").map(BigInt);
  for (let index = 0; index < leftParts.length; index += 1) {
    if (leftParts[index] < rightParts[index]) return -1;
    if (leftParts[index] > rightParts[index]) return 1;
  }
  return 0;
}

function matchesType(value, type) {
  switch (type) {
    case "object":
      return value !== null && typeof value === "object" && !Array.isArray(value);
    case "array":
      return Array.isArray(value);
    case "string":
      return typeof value === "string";
    case "boolean":
      return typeof value === "boolean";
    case "number":
      return typeof value === "number" && Number.isFinite(value);
    case "integer":
      return typeof value === "number" && Number.isInteger(value);
    default:
      throw new Error(`unsupported manifest schema type: ${String(type)}`);
  }
}

function isRfc3339DateTime(value) {
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.exec(
    value,
  );
  if (match === null || !Number.isFinite(Date.parse(value))) return false;
  const [, year, month, day, hour, minute, second] = match.map(Number);
  if (month < 1 || month > 12 || hour > 23 || minute > 59 || second > 59) {
    return false;
  }
  return new Date(Date.UTC(year, month - 1, day)).getUTCDate() === day;
}

function isAbsoluteUri(value) {
  try {
    const parsed = new URL(value);
    return parsed.protocol.length > 1;
  } catch {
    return false;
  }
}
