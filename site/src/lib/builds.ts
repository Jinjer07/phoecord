// The Discord Phoenix builds PhoeCord supports: the one place the FAQ, the wiki and docs/RUNBOOK.md
// take them from. A release that adds or drops a build changes this file and nothing else.

import type { Lang } from "../i18n";

/** Discord's current Stable, also its early-access Phoenix (Windows and Linux). */
export const STABLE = "2.0.102170";
/** Older Stable builds that still work. */
export const STABLE_OLDER = ["2.0.101989", "2.0.101652", "2.0.101321"];
/** Canary builds with every hook found (Windows). */
export const CANARY = ["2.0.102020", "2.0.102028", "2.0.102037", "2.0.102113", "2.0.102128", "2.0.102155", "2.0.102168", "2.0.102180", "2.0.102196", "2.0.102200", "2.0.102201", "2.0.102209", "2.0.102213", "2.0.102215", "2.0.102216", "2.0.102217", "2.0.102219", "2.0.102220", "2.0.102222", "2.0.102223", "2.0.102224", "2.0.102227", "2.0.102228", "2.0.102230", "2.0.102237", "2.0.102242", "2.0.102245", "2.0.102247", "2.0.102250", "2.0.102253", "2.0.102263", "2.0.102272", "2.0.102276", "2.0.102278", "2.0.102280", "2.0.102293", "2.0.102295", "2.0.102299", "2.0.102307", "2.0.102310", "2.0.102348", "2.0.102358"];
/** Of CANARY, the builds checked in their files only, never in a running client. */
export const CANARY_FILES_ONLY = ["2.0.102247", "2.0.102250", "2.0.102253", "2.0.102263", "2.0.102272", "2.0.102276", "2.0.102293", "2.0.102295", "2.0.102299", "2.0.102307", "2.0.102310", "2.0.102348", "2.0.102358"];
/** Stable builds on macOS (Apple Silicon). */
export const MACOS = ["2.0.102170", "2.0.101652", "2.0.101321"];

/** `a, b and c` in the page's language. */
export function list(builds: string[], lang: Lang): string {
  if (builds.length < 2) return builds.join("");
  return `${builds.slice(0, -1).join(", ")} ${{ en: "and", ru: "и", tr: "ve" }[lang]} ${builds[builds.length - 1]}`;
}
