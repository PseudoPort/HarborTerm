"""The computers behind the test gateway: a name server and one SSH host.

inside.py NAMESPACE_FILE SSH_PORT

The sockets are opened inside the namespace. The SSH host only passes the bytes
on to 127.0.0.1:SSH_PORT outside of it, where the real test server listens.
"""

import asyncio
import os
import socket
import struct
import sys

NAMES = {
    "db1.corp.test": "198.18.77.10",
    "main.db.test": "198.18.77.10",
}


class NameServer(asyncio.DatagramProtocol):
    def connection_made(self, transport):
        self.transport = transport

    def datagram_received(self, query, sender):
        labels, at = [], 12
        while query[at]:
            labels.append(query[at + 1 : at + 1 + query[at]].decode("ascii", "replace"))
            at += 1 + query[at]
        question = query[12 : at + 5]
        kind = struct.unpack("!H", query[at + 1 : at + 3])[0]
        address = NAMES.get(".".join(labels).lower())
        answers = b""
        if address and kind == 1:
            answers = b"\xc0\x0c" + struct.pack("!HHIH", 1, 1, 60, 4) + socket.inet_aton(address)
        flags = 0x8180 if address else 0x8183
        header = query[:2] + struct.pack("!HHHHH", flags, 1, 1 if answers else 0, 0, 0)
        self.transport.sendto(header + question + answers, sender)


async def copy(reader, writer):
    try:
        while data := await reader.read(65536):
            writer.write(data)
            await writer.drain()
        writer.write_eof()
    except OSError:
        writer.close()


async def main(names, ssh, ssh_port):
    async def pass_on(reader, writer):
        try:
            far_reader, far_writer = await asyncio.open_connection("127.0.0.1", ssh_port)
        except OSError as error:
            print("no SSH server:", error, flush=True)
            writer.close()
            return
        await asyncio.gather(copy(reader, far_writer), copy(far_reader, writer))
        writer.close()
        far_writer.close()

    await asyncio.get_running_loop().create_datagram_endpoint(NameServer, sock=names)
    server = await asyncio.start_server(pass_on, sock=ssh)
    await server.serve_forever()


def open_inside(namespace):
    outside = os.open("/proc/self/ns/net", os.O_RDONLY)
    inside = os.open(namespace, os.O_RDONLY)
    os.setns(inside, os.CLONE_NEWNET)
    names = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    names.bind(("198.18.77.53", 53))
    names.setblocking(False)
    ssh = socket.create_server(("198.18.77.10", 22))
    os.setns(outside, os.CLONE_NEWNET)
    return names, ssh


if __name__ == "__main__":
    asyncio.run(main(*open_inside(sys.argv[1]), int(sys.argv[2])))
