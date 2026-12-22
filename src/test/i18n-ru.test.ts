import { describe, it, expect } from "vitest";
import { en } from "@/i18n/locales/en";
import { ru } from "@/i18n/locales/ru";
import { SUPPORTED_LANGUAGES } from "@/i18n";

function flattenStrings(obj: Record<string, unknown>, prefix = ""): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(obj)) {
    const key = prefix ? `${prefix}.${k}` : k;
    if (typeof v === "string") {
      out[key] = v;
    } else if (v && typeof v === "object") {
      Object.assign(out, flattenStrings(v as Record<string, unknown>, key));
    }
  }
  return out;
}

function extractPlaceholders(str: string): string[] {
  return [...str.matchAll(/\{[a-zA-Z0-9_]+\}/g)].map((m) => m[0]).sort();
}

describe("Russian localization (ru)", () => {
  it("registers Russian in SUPPORTED_LANGUAGES while keeping English default", () => {
    expect(SUPPORTED_LANGUAGES[0].code).toBe("en");
    const ruMeta = SUPPORTED_LANGUAGES.find((l) => l.code === "ru");
    expect(ruMeta).toBeDefined();
    expect(ruMeta?.nativeName).toBe("Русский");
  });

  it("matches every key and placeholder in en.ts", () => {
    const enMap = flattenStrings(en as unknown as Record<string, unknown>);
    const ruMap = flattenStrings(ru as unknown as Record<string, unknown>);

    expect(Object.keys(ruMap).sort()).toEqual(Object.keys(enMap).sort());

    for (const [key, enVal] of Object.entries(enMap)) {
      const ruVal = ruMap[key];
      expect(ruVal.trim().length, `Empty RU string at ${key}`).toBeGreaterThan(0);
      expect(extractPlaceholders(ruVal), `Placeholder mismatch at ${key}`).toEqual(
        extractPlaceholders(enVal)
      );
    }
  });
});
