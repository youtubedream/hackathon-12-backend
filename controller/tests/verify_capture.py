"""Compare both Ethernet PCAPs from a single Santa delivery. Standard library only."""
from collections import Counter
from pathlib import Path
import ipaddress
import json
import struct
import sys


def require(condition, message):
    if not condition:
        raise ValueError(message)


def checksum_ok(data):
    padded = data + (b"\x00" if len(data) % 2 else b"")
    total = sum(word for (word,) in struct.iter_unpack("!H", padded))
    while total >> 16:
        total = (total & 0xffff) + (total >> 16)
    return total == 0xffff


def packets(path, child, api, port):
    data = path.read_bytes()
    order = {b"\xd4\xc3\xb2\xa1": "<", b"\xa1\xb2\xc3\xd4": ">"}.get(data[:4])
    require(order and len(data) >= 24, f"{path}: expected classic PCAP")
    require(struct.unpack_from(order + "I", data, 20)[0] == 1, "expected Ethernet")
    pos = 24
    while pos < len(data):
        _, _, size, original = struct.unpack_from(order + "IIII", data, pos)
        pos += 16
        frame = data[pos:pos + size]
        pos += size
        require(size == original == len(frame), "truncated frame")
        require(frame[12:14] == b"\x08\x00", "expected IPv4")
        ip = frame[14:14 + int.from_bytes(frame[16:18], "big")]
        ihl = (ip[0] & 15) * 4
        require(ip[9] == 6 and ihl >= 20, "expected TCP")
        src, dst = (str(ipaddress.IPv4Address(ip[i:i+4])) for i in (12, 16))
        require({src, dst} == {child, api}, "unexpected host")
        tcp = ip[ihl:]
        require(checksum_ok(ip[:ihl]), "bad IPv4 header checksum")
        pseudo = ip[12:20] + struct.pack("!BBH", 0, 6, len(tcp))
        require(checksum_ok(pseudo + tcp), "bad TCP checksum")
        ports = struct.unpack_from("!HH", tcp)
        require(ports[1 if src == child else 0] == port, "unexpected port")
        # Only TTL and the IPv4 header checksum should change across the router.
        identity = ip[:8] + ip[9:10] + ip[12:]
        yield identity, src, ip[8], tcp[13], tcp[(tcp[12] >> 4) * 4:]


def verify(directory):
    delivery = directory / "delivery.json"
    if delivery.exists():
        data = json.loads(delivery.read_text(encoding="utf-8"))
        child, api, port = data["child"], data["api"], data["port"]
        wish, hops = data["wish"], data["hops"]
    else:
        # Captures saved before live editing used a fixed one-router topology.
        config = directory / "topology.json"
        if not config.exists():
            config = Path(__file__).resolve().parents[1] / "src" / "topology.json"
        topology = json.loads(config.read_text(encoding="utf-8"))
        if "children" in topology:
            child = topology["links"]["child-lan"]["a"]["address"]
            api = topology["links"]["api-lan"]["a"]["address"]
            port = topology["apis"]["api"]["listenPort"]
            wish = topology["children"]["child"]["wish"]
        else:
            child = topology["child"]["interfaces"][0]["address"]
            api = topology["api"]["interfaces"][0]["address"]
            port = topology["api"]["config"]["listenPort"]
            wish = topology["child"]["config"]["wish"]
        hops = 1
    left = list(packets(directory / "to-child.pcap", child, api, port))
    right = list(packets(directory / "to-api.pcap", child, api, port))
    # Simultaneous FINs can appear in a different order on the two interfaces.
    expected = Counter((key, ttl - hops if src == child else ttl + hops)
                       for key, src, ttl, _, _ in left)
    require(expected == Counter((key, ttl) for key, _, ttl, _, _ in right),
            "missing, changed or incorrectly forwarded packet")
    require(any(src == child and flags & 0x12 == 2 for _, src, _, flags, _ in left),
            "missing SYN")
    require(any(src == api and flags & 0x12 == 0x12 for _, src, _, flags, _ in left),
            "missing SYN-ACK")
    print(f"Matched {len(left)} frames per interface, valid IPv4 and TCP checksums, TTL difference {hops} in both directions")
    for src, start, field in [(child, b"POST /letters HTTP/1.1", "wish"),
                              (api, b"HTTP/1.1 200 OK", "gift")]:
        stream = b"".join(payload for _, host, _, _, payload in left if host == src)
        _, _, body = stream.partition(b"\r\n\r\n")
        require(stream.startswith(start + b"\r\n") and json.loads(body) == {field: wish},
                f"invalid HTTP message from {src}")
        require(stream.count(start) == 1, "duplicate HTTP message")
        ttl = next(ttl for _, host, ttl, _, payload in left if host == src and payload)
        incoming = ttl if src == child else ttl + hops
        print(f"{src} {start.decode()} {body.decode()} TTL {incoming} -> {incoming - hops}")


if __name__ == "__main__":
    verify(Path(sys.argv[1]))
