import { MAX_ROUTES } from "./constants.js";
import { dslError, type DslError } from "./errors.js";
import { contains, formatIPv4, isPrivateIPv4, overlaps, parseCidr, parseIPv4, type Cidr } from "./ipv4.js";
import type { Command, InterfaceContext, Result, RouterConfig, RouterContext } from "./types.js";

type AddressCommand = Extract<Command, { type: "address" }>;
type RouteCommand = Extract<Command, { type: "route" }>;

function readCidr(value: string, line: number): Cidr | DslError {
  const parsed = parseCidr(value);
  if (parsed === "INVALID_IPV4") {
    return dslError(line, parsed, "IPv4は0〜255の十進数4個をドットで区切り、余分な先頭の0を除いてください。");
  }
  if (parsed === "INVALID_CIDR") {
    return dslError(line, parsed, "IPv4の後に / と0〜32のプレフィックス長を指定してください。");
  }
  return parsed;
}

// Invalid snapshot data is a service error, not a mistake in the player's DSL.
function contextCidr(value: string): Cidr {
  const parsed = parseCidr(value);
  if (typeof parsed === "string") throw new Error("Invalid CIDR in RouterContext");
  return parsed;
}

function checkAddress(cmd: AddressCommand, port: InterfaceContext | undefined): Cidr | DslError {
  const { interface: name, line } = cmd;
  if (!/^eth[0-9]+$/.test(name)) {
    return dslError(line, "INVALID_INTERFACE", "インターフェース名は eth に続けて数字を指定してください。");
  }
  if (!port) {
    return dslError(line, "INTERFACE_NOT_FOUND", `${name} はこのルーターに存在しません。`);
  }
  const cidr = readCidr(cmd.cidr, line);
  if ("code" in cidr) return cidr;
  const { address, prefixLength, network, broadcast } = cidr;
  if (prefixLength < 1 || prefixLength > 30) {
    return dslError(line, "INVALID_CIDR", "address のプレフィックス長は1〜30にしてください。");
  }
  if (!isPrivateIPv4(address)) {
    return dslError(line, "INVALID_ARGUMENT", "address にはプライベートIPv4アドレスを指定してください。");
  }
  if (address === network || address === broadcast) {
    return dslError(line, "INVALID_ARGUMENT", "ネットワークアドレスとブロードキャストアドレスは使用できません。");
  }
  const peer = parseIPv4(port.peerAddress);
  if (peer === null) throw new Error("Invalid peer address in RouterContext");
  if (address === peer) {
    return dslError(line, "INVALID_ARGUMENT", `接続相手の ${port.peerAddress} とは別のIPを指定してください。`);
  }
  if (prefixLength !== port.prefixLength || !contains(cidr, peer)) {
    return dslError(
      line,
      "SUBNET_MISMATCH",
      `${name} の接続相手 ${port.peerAddress}/${port.prefixLength} と同じサブネットを指定してください。`,
    );
  }
  return cidr;
}

function checkRoute(
  cmd: RouteCommand,
  { connected, local, peers }: ReturnType<typeof resolveInterfaces>,
): Cidr | DslError {
  const { destination, via, line } = cmd;
  const cidr = readCidr(destination, line);
  if ("code" in cidr) return cidr;
  if (cidr.address !== cidr.network) {
    return dslError(
      line,
      "INVALID_NETWORK_ADDRESS",
      `宛先のホスト部を0にしてください。ネットワークは ${formatIPv4(cidr.network)}/${cidr.prefixLength} です。`,
    );
  }
  if (connected.has(destination)) {
    return dslError(
      line,
      "INVALID_NETWORK_ADDRESS",
      `${destination} は直接接続されているため経路の指定は不要です。`,
    );
  }
  if (parseIPv4(via) === null || local.has(via)) {
    return dslError(line, "INVALID_GATEWAY", "次ホップには自分以外の有効なIPv4アドレスを指定してください。");
  }
  if (!peers.has(via)) {
    return dslError(line, "UNREACHABLE_GATEWAY", `${via} は直接接続された相手のIPではありません。`);
  }
  return cidr;
}

function resolveInterfaces(
  context: RouterContext,
  updates: ReadonlyMap<string, { cidr: Cidr; line: number }>,
  errors: DslError[],
) {
  // Build all final link endpoints before resolving any next hop.
  const links = context.interfaces.map((port) => {
    const update = updates.get(port.name);
    const cidr = update?.cidr ?? contextCidr(`${port.address}/${port.prefixLength}`);
    return { port, cidr, line: update?.line };
  });
  const others = context.otherLinkNetworks.map(contextCidr);
  const interfaces: Record<string, string> = {};
  const local = new Set<string>();
  const peers = new Set<string>();
  const connected = new Set<string>();
  for (const { port, cidr, line } of links) {
    const address = formatIPv4(cidr.address);
    interfaces[port.name] = `${address}/${cidr.prefixLength}`;
    local.add(address);
    peers.add(port.peerAddress);
    connected.add(`${formatIPv4(cidr.network)}/${cidr.prefixLength}`);

    if (line === undefined) continue;
    const conflict =
      links.some((other) => other.port.linkId !== port.linkId && overlaps(cidr, other.cidr)) ||
      others.some((other) => overlaps(cidr, other));
    if (conflict) {
      errors.push(dslError(line, "SUBNET_OVERLAP", `${port.name} のサブネットが他のリンクと重複しています。`));
    }
  }

  return { interfaces, connected, local, peers };
}

function collectCommands(commands: readonly Command[], context: RouterContext, errors: DslError[]) {
  const ports = new Map(context.interfaces.map((port) => [port.name, port]));
  const updates = new Map<string, { cidr: Cidr; line: number }>();
  const routes: RouteCommand[] = [];
  let hostname: string | undefined;
  let forwarding: boolean | undefined;

  for (const cmd of commands) {
    const { line } = cmd;
    switch (cmd.type) {
      case "hostname":
        if (!/^[a-z][a-z0-9_-]{0,30}$/.test(cmd.value)) {
          errors.push(
            dslError(
              line,
              "INVALID_HOSTNAME",
              "名前は英小文字で始め、英小文字・数字・ハイフン・下線の31文字以内にしてください。",
            ),
          );
        } else if (hostname !== undefined) {
          errors.push(dslError(line, "DUPLICATE_COMMAND", "hostname は1回だけ指定してください。"));
        } else {
          hostname = cmd.value;
        }
        break;
      case "forward":
        if (forwarding !== undefined) {
          errors.push(dslError(line, "DUPLICATE_COMMAND", "forward は1回だけ指定してください。"));
        } else {
          forwarding = cmd.enabled;
        }
        break;
      case "address": {
        const cidr = checkAddress(cmd, ports.get(cmd.interface));
        if ("code" in cidr) {
          errors.push(cidr);
        } else if (updates.has(cmd.interface)) {
          errors.push(
            dslError(line, "DUPLICATE_ADDRESS", `${cmd.interface} の address は1回だけ指定してください。`),
          );
        } else {
          updates.set(cmd.interface, { cidr, line });
        }
        break;
      }
      case "route":
        routes.push(cmd);
        break;
    }
  }

  return { hostname, forwarding, updates, routes };
}

export function validate(commands: readonly Command[], context: RouterContext): Result<RouterConfig> {
  const errors: DslError[] = [];
  const { hostname, forwarding, updates, routes } = collectCommands(commands, context, errors);
  const network = resolveInterfaces(context, updates, errors);
  const destinations = new Map<string, { cidr: Cidr; via: string }>();
  for (const [index, cmd] of routes.entries()) {
    if (index === MAX_ROUTES) {
      errors.push(
        dslError(cmd.line, "LIMIT_EXCEEDED", `default を含めて経路は${MAX_ROUTES}件以内にしてください。`),
      );
      break;
    }
    const cidr = checkRoute(cmd, network);
    if ("code" in cidr) {
      errors.push(cidr);
    } else if (destinations.has(cmd.destination)) {
      errors.push(dslError(cmd.line, "DUPLICATE_ROUTE", `${cmd.destination} の経路は1回だけ指定してください。`));
    } else {
      destinations.set(cmd.destination, { cidr, via: cmd.via });
    }
  }

  if (errors.length) {
    errors.sort((a, b) => (a.line ?? 0) - (b.line ?? 0));
    return { success: false, errors };
  }
  const sortedRoutes = [...destinations]
    .sort(([, a], [, b]) => a.cidr.network - b.cidr.network || a.cidr.prefixLength - b.cidr.prefixLength)
    .map(([destination, { via }]) => ({ destination, via }));
  return {
    success: true,
    data: {
      hostname: hostname ?? context.hostname ?? context.routerId,
      ipv4Forwarding: forwarding ?? context.ipv4Forwarding,
      interfaces: network.interfaces,
      routes: sortedRoutes,
    },
  };
}
