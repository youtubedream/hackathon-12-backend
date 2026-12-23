import { isIPv4 } from "node:net";

export interface Cidr {
  address: number;
  prefixLength: number;
  network: number;
  broadcast: number;
}

export function parseIPv4(value: string): number | null {
  if (!isIPv4(value)) return null;
  return value.split(".").reduce((ip, octet) => ip * 256 + Number(octet), 0);
}

export function formatIPv4(ip: number): string {
  return [ip >>> 24, (ip >>> 16) & 255, (ip >>> 8) & 255, ip & 255].join(".");
}

export function parseCidr(value: string): Cidr | "INVALID_IPV4" | "INVALID_CIDR" {
  const parts = value.split("/");
  if (parts.length !== 2 || !/^(0|[1-9][0-9]?)$/.test(parts[1])) return "INVALID_CIDR";
  const prefixLength = Number(parts[1]);
  if (prefixLength > 32) return "INVALID_CIDR";
  const address = parseIPv4(parts[0]);
  if (address === null) return "INVALID_IPV4";

  // Arithmetic keeps the full unsigned range, including a /0 block of size 2^32.
  const size = 2 ** (32 - prefixLength);
  const network = address - (address % size);
  return { address, prefixLength, network, broadcast: network + size - 1 };
}

export function isPrivateIPv4(ip: number): boolean {
  const first = ip >>> 24;
  const second = (ip >>> 16) & 255;
  return first === 10 || (first === 172 && second >= 16 && second <= 31) || (first === 192 && second === 168);
}

export function contains(subnet: Cidr, ip: number): boolean {
  return subnet.network <= ip && ip <= subnet.broadcast;
}

export function overlaps(a: Cidr, b: Cidr): boolean {
  return a.network <= b.broadcast && b.network <= a.broadcast;
}
