import type { DslError } from "./errors.js";

export type Command =
  | { type: "hostname"; value: string; line: number }
  | { type: "address"; interface: string; cidr: string; line: number }
  | { type: "forward"; enabled: boolean; line: number }
  | { type: "route"; destination: string; via: string; line: number };

export interface StaticRoute {
  destination: string;
  via: string;
}

export interface RouterConfig {
  hostname: string;
  ipv4Forwarding: boolean;
  interfaces: Record<string, string>;
  routes: StaticRoute[];
}

export interface InterfaceContext {
  name: string;
  linkId: string;
  address: string;
  peerAddress: string;
  prefixLength: number;
}

/** A snapshot of one validated topology, with each link oriented toward its peer. */
export interface RouterContext {
  routerId: string;
  hostname: string | null;
  ipv4Forwarding: boolean;
  interfaces: readonly InterfaceContext[];
  /** Network CIDRs of links not attached to this router. */
  otherLinkNetworks: readonly string[];
}

export type Result<T> = { success: true; data: T } | { success: false; errors: DslError[] };
