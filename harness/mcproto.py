#!/usr/bin/env python3
"""Minimal Minecraft protocol client: enough to prove a server accepts a login.

Deliberately tiny and dependency-free. It exists because "can we join a real server"
was a yes/no question that deserved a hard answer rather than an opinion. With it a
vanilla 1.16.5 server was verified: handshake -> login start -> set compression ->
Login Success -> Join Game (survival, minecraft:overworld).

Usage:  python3 harness/mcproto.py [host] [port] [name]

Exit code 0 means a real Join Game packet arrived.

This is NOT the bot: it does not perceive, decide or play. The bot is in apps/.
"""
import socket, struct, zlib, io, time

class MC:
    def __init__(self, host='127.0.0.1', port=25565, name='mcbot', proto=754):
        self.s = socket.create_connection((host, port), timeout=20)
        self.f = self.s.makefile('rb')
        self.comp = False
        hs = self.vi(proto)+self.vi(len(host))+host.encode()+struct.pack('>H',port)+self.vi(2)
        self.raw(self.vi(0)+hs)
        ls = self.vi(len(name))+name.encode()
        self.raw(self.vi(0)+ls)
    @staticmethod
    def vi(n):
        out=b''
        while True:
            b=n&0x7f; n>>=7
            if n: out+=bytes([b|0x80])
            else: return out+bytes([b])
    def rvi(self, f=None):
        f = f or self.f
        n=0;sh=0
        while True:
            b=f.read(1)
            if not b: raise EOFError
            v=b[0]; n|=(v&0x7f)<<sh
            if not v&0x80: return n
            sh+=7
    def rstr(self, f):
        n=self.rvi(f); return f.read(n).decode('utf-8','replace')
    def raw(self, body):
        self.s.sendall(self.vi(len(body))+body)
    def send(self, pid, data=b''):
        body=self.vi(pid)+data
        if self.comp:
            self.raw(self.vi(0)+body)     # uncompressed: dlen=0
        else:
            self.raw(body)
    def recv(self):
        ln=self.rvi()
        if ln==0: return None,None
        if self.comp:
            dlen=self.rvi()
            data=self.f.read(ln-len(self.vi(dlen)))
            if dlen: data=zlib.decompress(data)
        else:
            data=self.f.read(ln)
        f=io.BytesIO(data); pid=self.rvi(f)
        return pid, f.read()
    def login(self):
        while True:
            pid,rest=self.recv()
            if pid==0x03:
                thr=struct.unpack('>i', rest[:4])[0]; self.comp=True
                if thr<0: self.comp=False
                return 'compress'
            if pid==0x02: return 'plain'
            if pid==0x00:
                return 'disconnect: '+self.rstr(io.BytesIO(rest))

def check_join(host='127.0.0.1', port=25565, name='mcbot'):
    """Connect, log in, and report whether Join Game arrived."""
    m = MC(host, port, name)
    how = m.login()
    print('login:', how)
    if how == 'plain' or how == 'compress':
        pass
    elif how and how.startswith('disconnect'):
        print('rejected:', how)
        return False
    joined = None
    for _ in range(200):
        pid, rest = m.recv()
        if pid is None:
            break
        if pid == 0x24:            # Join Game
            f = io.BytesIO(rest)
            eid = struct.unpack('>i', f.read(4))[0]
            gm = f.read(1)[0]
            m.rvi(f); world = m.rstr(f)
            print(f'JOIN GAME: entity={eid} gamemode={gm} world={world}')
            joined = True
            break
    m.s.close()
    return bool(joined)


if __name__ == '__main__':
    import sys
    host = sys.argv[1] if len(sys.argv) > 1 else '127.0.0.1'
    port = int(sys.argv[2]) if len(sys.argv) > 2 else 25565
    who = sys.argv[3] if len(sys.argv) > 3 else 'mcbot'
    raise SystemExit(0 if check_join(host, port, who) else 1)
