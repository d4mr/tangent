import * as stylex from "@stylexjs/stylex";

const DARK = "@media (prefers-color-scheme: dark)";

/** Greys, except for how full an account is and how lately it was used. */
export const color = stylex.defineVars({
  plane: { default: "#fafaf9", [DARK]: "#0f0f0e" },
  surface: { default: "#ffffff", [DARK]: "#181817" },
  raised: { default: "#ffffff", [DARK]: "#3a3a37" },
  fill: { default: "rgba(24, 24, 16, 0.045)", [DARK]: "rgba(255, 255, 245, 0.06)" },
  press: { default: "rgba(24, 24, 16, 0.085)", [DARK]: "rgba(255, 255, 245, 0.11)" },
  line: { default: "rgba(24, 24, 16, 0.09)", [DARK]: "rgba(255, 255, 245, 0.095)" },
  ink: { default: "#1a1a18", [DARK]: "#f0f0ed" },
  soft: { default: "#6c6c67", [DARK]: "#a3a29d" },
  faint: { default: "#b8b8b2", [DARK]: "#5e5d59" },
  mark: { default: "#3d3d39", [DARK]: "#cfcec9" },
  over: { default: "#a35f00", [DARK]: "#f0a93a" },
  full: { default: "#c4302f", [DARK]: "#f2696a" },
  today: { default: "#2a9d5c", [DARK]: "#45c07d" },
  week: { default: "#c98500", [DARK]: "#e3a83a" },
  scrim: { default: "rgba(24, 24, 16, 0.2)", [DARK]: "rgba(0, 0, 0, 0.55)" },
});

export const shadow = stylex.defineVars({
  card: { default: "0 0 0 1px rgba(24, 24, 16, 0.075), 0 1px 2px rgba(24, 24, 16, 0.05)", [DARK]: "0 0 0 1px rgba(255, 255, 245, 0.09)" },
  small: { default: "0 0 0 0.5px rgba(24, 24, 16, 0.12), 0 1px 2px rgba(24, 24, 16, 0.12)", [DARK]: "0 1px 2px rgba(0, 0, 0, 0.4)" },
  high: { default: "0 0 0 1px rgba(24, 24, 16, 0.08), 0 24px 64px -12px rgba(24, 24, 16, 0.28)", [DARK]: "0 0 0 1px rgba(255, 255, 245, 0.11), 0 24px 64px -12px rgba(0, 0, 0, 0.8)" },
  focus: { default: "0 0 0 1px rgba(24, 24, 16, 0.28), 0 0 0 4px rgba(24, 24, 16, 0.07)", [DARK]: "0 0 0 1px rgba(255, 255, 245, 0.32), 0 0 0 4px rgba(255, 255, 245, 0.08)" },
});

export const font = stylex.defineVars({
  text: 'system-ui, -apple-system, "Segoe UI", sans-serif',
  mono: 'ui-monospace, "SF Mono", Menlo, monospace',
});

export const motion = stylex.defineVars({
  press: "transform 140ms cubic-bezier(0.23, 1, 0.32, 1), background-color 100ms",
  slide: "280ms cubic-bezier(0.32, 0.72, 0, 1)",
});
