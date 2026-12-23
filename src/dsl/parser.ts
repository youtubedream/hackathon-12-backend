import { DEFAULT_ROUTE, MAX_LINES, MAX_SOURCE_BYTES } from "./constants.js";
import { dslError, type DslError } from "./errors.js";
import type { Command, Result } from "./types.js";

function parseLine(tokens: string[], line: number): Command | DslError {
  const [name, first, second, third] = tokens;
  const usage = (syntax: string) =>
    dslError(line, "INVALID_ARGUMENT_COUNT", `引数の数を確認してください。書式は「${syntax}」です。`);
  const missingVia = () => dslError(line, "INVALID_ARGUMENT", "次ホップの前に via を指定してください。");

  switch (name) {
    case "hostname":
      if (tokens.length !== 2) return usage("hostname 名前");
      return { type: name, value: first, line };
    case "address":
      if (tokens.length !== 3) return usage("address インターフェース IPv4/長さ");
      return { type: name, interface: first, cidr: second, line };
    case "forward":
      if (tokens.length !== 2) return usage("forward on|off");
      if (first !== "on" && first !== "off") {
        return dslError(line, "INVALID_ARGUMENT", "forward には on または off を指定してください。");
      }
      return { type: name, enabled: first === "on", line };
    case "route":
      if (tokens.length !== 4) return usage("route 宛先/長さ via 次ホップ");
      if (second !== "via") return missingVia();
      return { type: name, destination: first, via: third, line };
    case "default":
      if (tokens.length !== 3) return usage("default via 次ホップ");
      if (first !== "via") return missingVia();
      return { type: "route", destination: DEFAULT_ROUTE, via: second, line };
    default:
      return dslError(
        line,
        "UNKNOWN_COMMAND",
        "hostname、address、forward、route、default のいずれかを指定してください。",
      );
  }
}

export function parse(source: string): Result<Command[]> {
  if (Buffer.byteLength(source, "utf8") > MAX_SOURCE_BYTES) {
    return {
      success: false,
      errors: [dslError(null, "LIMIT_EXCEEDED", `入力はUTF-8で${MAX_SOURCE_BYTES}バイト以内にしてください。`)],
    };
  }

  const lines = source.split(/\r?\n/);
  if (source.endsWith("\n")) lines.pop();
  if (lines.length > MAX_LINES) {
    return {
      success: false,
      errors: [dslError(MAX_LINES + 1, "LIMIT_EXCEEDED", `入力は${MAX_LINES}行以内にしてください。`)],
    };
  }

  const commands: Command[] = [];
  const errors: DslError[] = [];
  for (const [index, raw] of lines.entries()) {
    const line = index + 1;
    if (raw.includes("\r")) {
      errors.push(dslError(line, "INVALID_ARGUMENT", "改行には LF または CRLF を使用してください。"));
      continue;
    }
    const tokens = raw
      .split("#", 1)[0]
      .split(/[ \t]+/)
      .filter(Boolean);
    if (tokens.length === 0) continue;
    const parsed = parseLine(tokens, line);
    if ("code" in parsed) errors.push(parsed);
    else commands.push(parsed);
  }
  return errors.length ? { success: false, errors } : { success: true, data: commands };
}
