import type { RoleCharter } from "../../api/fleet.ts";

export const CHARTER_TOKEN_LIMIT = 400;

// Mirror the host's fixed-point estimate for the full serialized charter.
const punctuation = /[!-/:-@[-`{-~]/;
const han = /[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]/u;
const supplementaryHan = /[\u{20000}-\u{2ee5f}\u{2f800}-\u{2fa1f}\u{30000}-\u{33fff}]/u;
const kana = /[\u3000-\u30ff\u31f0-\u31ff\uff01-\uff9f\u{1aff0}-\u{1b16f}]/u;
const hangul = /[\u1100-\u11ff\u3130-\u318f\ua960-\ua97f\uac00-\ud7ff\uffa0-\uffdc]/u;
const emoji = /[\u2600-\u27bf\u{1f000}-\u{1faff}]/u;
const emojiSelector = /[\u200d\ufe0e-\ufe0f]/u;
const utf8 = new TextEncoder();

function tokenUnits(character: string): number {
  if (character.charCodeAt(0) <= 0x7f) return punctuation.test(character) ? 35 : 20;
  if (han.test(character)) return 112;
  if (supplementaryHan.test(character) || emoji.test(character)) return 140;
  if (kana.test(character) || emojiSelector.test(character)) return 70;
  if (hangul.test(character)) return 84;
  return utf8.encode(character).length * 35;
}

export function estimateCharterTokens(charter: RoleCharter): number {
  let units = 0;
  for (const character of JSON.stringify(charter)) units += tokenUnits(character);
  return Math.ceil(units / 70);
}
