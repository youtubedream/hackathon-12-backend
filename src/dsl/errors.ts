export type DslErrorCode =
  | "UNKNOWN_COMMAND"
  | "INVALID_ARGUMENT_COUNT"
  | "INVALID_ARGUMENT"
  | "INVALID_HOSTNAME"
  | "INVALID_IPV4"
  | "INVALID_CIDR"
  | "INVALID_NETWORK_ADDRESS"
  | "INVALID_INTERFACE"
  | "INTERFACE_NOT_FOUND"
  | "INVALID_GATEWAY"
  | "UNREACHABLE_GATEWAY"
  | "DUPLICATE_COMMAND"
  | "DUPLICATE_ADDRESS"
  | "DUPLICATE_ROUTE"
  | "SUBNET_MISMATCH"
  | "SUBNET_OVERLAP"
  | "LIMIT_EXCEEDED";

export interface DslError {
  code: DslErrorCode;
  message: string;
  line: number | null;
}

export function dslError(line: number | null, code: DslErrorCode, message: string): DslError {
  return { code, message, line };
}
