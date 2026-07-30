/**
 * Validate the JSON-Schema subset used by release/manifest.schema.json.
 *
 * This module is the single shape-validation implementation for both the
 * offline publish gate and the manifest Worker. Policy rules that compare
 * fields (for example minimum <= current) remain in the publish gate.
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

  return problems;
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
