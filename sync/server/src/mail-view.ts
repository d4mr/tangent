import { templates } from "./email.generated.ts";

// Slots are text nodes only. Substitute once so a device name cannot become markup
// or introduce another substitution. Never interpolate into a URL or attribute.
function fill(template: { html: string; text: string }, fields: Record<string, string>) {
  const slot = /\{\{(\w+)\}\}/g;
  const value = (_: string, name: string) => {
    if (!Object.hasOwn(fields, name)) throw Error("Unknown email field");
    return fields[name];
  };
  return {
    text: template.text.replace(slot, value),
    html: template.html.replace(slot, (_, name) => value(_, name)
      .replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll("\n", "<br />")),
  };
}

export function codeParts(fields: { title: string; preview: string; intro: string; digits: string; help: string; reason: string }) {
  return fill(templates.code, fields);
}

export function noticeParts(title: string, body: string) {
  return fill(templates.notice, {
    title, body,
    preview: "Review this activity in Tangent Sync.",
    reason: "Tangent sent this notice about activity involving your email address.",
  });
}
