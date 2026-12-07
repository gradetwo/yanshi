//
//
//
export const STAMP_TOKEN = "[A-Za-z0-9_-]+";
export const STAMP_PREFIXES = ["yanshi-shell", "yanshi-online"];

export function stampRegExp(prefix) {
  return new RegExp(`${prefix}-${STAMP_TOKEN}`, "g");
}

export function setStamp(text, prefix, value) {
  return text.replace(stampRegExp(prefix), `${prefix}-${value}`);
}
