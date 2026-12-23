import { parse } from "./parser.js";
import type { Result, RouterConfig, RouterContext } from "./types.js";
import { validate } from "./validator.js";

export function compile(source: string, context: RouterContext): Result<RouterConfig> {
  const parsed = parse(source);
  return parsed.success ? validate(parsed.data, context) : parsed;
}
