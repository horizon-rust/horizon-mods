#!/usr/bin/env python3
"""Run Chat Guard on a real dedicated server, with bare protocol clients (offline mode, a flat world).

    python3 tests/dedicated.py --engine HORIZON --binary OUT/horizon-engine --resources RESOURCES --out RUNS

HORIZON is the checkout the engine was built from (its tools/ drive the server and the wire), OUT the
native server export. Everything runs in fresh folders under RUNS. The slurs the run types are the point
of the test; they are never printed.
"""
import argparse
import json
import os
from pathlib import Path
import re
import socket
import struct
import sys
import tempfile
import threading
import time
import zlib

SLUR = 'n1gg3r'
SLUR_NAME = 'N1gger_Fan'

# Clientbound play packets.
CONTAINER_SET_SLOT, DISCONNECT, DISGUISED_CHAT, KEEP_ALIVE = 20, 32, 33, 45
OPEN_SCREEN, OPEN_SIGN_EDITOR, PLAYER_CHAT, PLAYER_POSITION, SYSTEM_CHAT = 60, 61, 66, 73, 124
CHAT_KINDS = (SYSTEM_CHAT, DISGUISED_CHAT, PLAYER_CHAT)


def check(condition, what):
    if not condition:
        raise AssertionError(what)
    print(f'ok: {what}', flush=True)


def client_type(engine):
    sys.path.insert(0, str(engine / 'tools'))
    import lab
    from vanilla_login import Connection, string

    def nbt(data, pos, kind, key, texts):
        """Walks network NBT, collecting the strings of `text` components."""
        if kind == 0:
            return pos
        if kind in (1, 2, 3, 4, 5, 6):
            return pos + (1, 2, 4, 8, 4, 8)[kind - 1]
        if kind == 8:
            size = int.from_bytes(data[pos:pos + 2], 'big')
            if key in ('text', ''):
                texts.append(data[pos + 2:pos + 2 + size].decode('utf-8', 'replace'))
            return pos + 2 + size
        if kind in (7, 11, 12):
            return pos + 4 + int.from_bytes(data[pos:pos + 4], 'big') * {7: 1, 11: 4, 12: 8}[kind]
        if kind == 9:
            entry, count = data[pos], int.from_bytes(data[pos + 1:pos + 5], 'big')
            pos += 5
            for _ in range(count):
                pos = nbt(data, pos, entry, key, texts)
            return pos
        while True:  # compound
            entry = data[pos]
            pos += 1
            if entry == 0:
                return pos
            size = int.from_bytes(data[pos:pos + 2], 'big')
            name = data[pos + 2:pos + 2 + size].decode()
            pos = nbt(data, pos + 2 + size, entry, name, texts)

    class Client(Connection):
        def __init__(self, port, name):
            super().__init__('127.0.0.1', port)
            self.name = name
            self.packets = []
            self.failure = None
            self.closing = False
            self.sequence = 0
            self.write_lock = threading.Lock()
            self.changed = threading.Condition()
            self.send(0, lab.varint(777) + string('127.0.0.1') + struct.pack('>H', port) + b'\x02')
            self.send(0, string(name) + lab.offline_uuid(name).bytes)
            while True:
                kind, data = self.receive()
                if kind == 3:
                    self.threshold = lab.parse_varint(data, 0)[1]
                elif kind == 2:
                    break
                elif kind == 0:
                    raise RuntimeError(f'login rejected: {data!r}')
            self.send(3)
            self.send(0, string('en_us') + bytes([4, 0, 1, 127, 1, 0, 1, 0]))
            while True:
                kind, data = self.receive()
                if kind == 15:
                    self.send(7, b'\0')
                elif kind in (4, 5):
                    self.send(kind, data)
                elif kind == 3:
                    self.send(3)
                    break
                elif kind == 2:
                    raise RuntimeError(f'refused: {data!r}')
            self.sock.settimeout(None)
            threading.Thread(target=self.read, daemon=True).start()

        def send(self, packet_id, payload=b''):
            with self.write_lock:
                super().send(packet_id, payload)

        def read(self):
            try:
                while True:
                    kind, data = self.receive()
                    if kind == KEEP_ALIVE:
                        self.send(28, data)
                    elif kind == PLAYER_POSITION:
                        end, teleport = lab.parse_varint(data, 0)
                        x, y, z = struct.unpack_from('>ddd', data, end)
                        self.send(0, lab.varint(teleport) + struct.pack('>dddff', x, y, z, 0, 0))
                        self.send(44)  # PlayerLoaded
                    elif kind == 11:  # chunk batch finished
                        self.send(11, struct.pack('>f', 25.0))
                    elif kind == DISCONNECT:
                        texts = []
                        nbt(data, 1, data[0], '', texts)
                        raise RuntimeError('disconnected: ' + ''.join(texts))
                    elif kind in (*CHAT_KINDS, OPEN_SCREEN, OPEN_SIGN_EDITOR, CONTAINER_SET_SLOT):
                        with self.changed:
                            self.packets.append((kind, data))
                            self.changed.notify_all()
            except (EOFError, OSError, RuntimeError, zlib.error) as error:
                with self.changed:
                    if not self.closing:
                        self.failure = error
                    self.changed.notify_all()

        def close(self):
            self.closing = True
            try:
                self.sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            self.sock.close()

        def mark(self):
            with self.changed:
                return len(self.packets)

        def wait(self, predicate, since, what, timeout=20):
            end = time.monotonic() + timeout
            with self.changed:
                while True:
                    for packet in self.packets[since:]:
                        if predicate(packet):
                            return packet
                    if self.failure is not None:
                        raise AssertionError(f'{self.name}: {what}: {self.failure}')
                    if time.monotonic() >= end:
                        raise AssertionError(f'{self.name}: {what}; got {self.system_lines(since)}')
                    self.changed.wait(0.2)

        def system_lines(self, since=0):
            lines = []
            for kind, data in self.packets[since:]:
                if kind == SYSTEM_CHAT:
                    texts = []
                    nbt(data, 1, data[0], '', texts)
                    lines.append(''.join(texts))
            return lines

        def told(self, text, since):
            """The system line holding `text`."""
            self.wait(lambda p: p[0] == SYSTEM_CHAT and text.encode() in p[1], since, f'no line with {text!r}')
            return next(line for line in self.system_lines(since) if text in line)

        def heard(self, text, since):
            self.wait(lambda p: p[0] in CHAT_KINDS and text.encode() in p[1], since, f'did not hear {text!r}')

        def not_heard(self, text, since):
            return not any(k in CHAT_KINDS and text.encode() in d for k, d in self.packets[since:])

        def say(self, message):
            self.send(9, string(message) + struct.pack('>qq', int(time.time() * 1000), 0) + bytes([0, 0])
                      + bytes(3) + bytes([0]))

        def command(self, line):
            self.send(7, string(line))

        def use_on(self, x, y, z):
            """Right-clicks the top of the block at x y z with the held item."""
            self.sequence += 1
            packed = ((x & 0x3ffffff) << 38) | ((z & 0x3ffffff) << 12) | (y & 0xfff)
            self.send(66, lab.varint(0) + struct.pack('>Q', packed) + lab.varint(1)
                      + struct.pack('>fff', 0.5, 1.0, 0.5) + bytes(2) + lab.varint(self.sequence))

        def select(self, slot):
            self.send(54, struct.pack('>h', slot))

        def sign(self, pos, lines):
            x, y, z = pos
            packed = ((x & 0x3ffffff) << 38) | ((z & 0x3ffffff) << 12) | (y & 0xfff)
            self.send(62, struct.pack('>Q', packed) + b''.join(string(line) for line in lines) + lab.varint(1))

        def book(self, slot, pages, title=None):
            body = lab.varint(slot) + lab.varint(len(pages)) + b''.join(string(page) for page in pages)
            self.send(24, body + (b'\0' if title is None else b'\x01' + string(title)))

        def shift_click(self, window, slot):
            """ContainerClick, quick move, with no predicted changes: the server resends what differs."""
            self.send(18, lab.varint(window) + lab.varint(0) + struct.pack('>hb', slot, 0) + lab.varint(1)
                      + lab.varint(0) + b'\0')

        def rename(self, name):
            self.send(49, string(name))

    return Client


class Run:
    def __init__(self, args, folder):
        self.args, self.folder = args, folder
        self.client = client_type(args.engine)
        import lab
        from server_bench import DONE, Server
        self.lab, self.Server, self.DONE = lab, Server, DONE
        self.port = lab.free_port()
        self.clients = []
        self.server = None
        properties = {
            'online-mode': 'false', 'white-list': 'false', 'server-ip': '127.0.0.1', 'server-port': self.port,
            'level-seed': 1, 'level-type': 'minecraft:flat', 'generate-structures': 'false', 'gamemode': 'creative',
            'force-gamemode': 'true', 'spawn-protection': 0, 'view-distance': 4, 'simulation-distance': 4,
            'spawn-monsters': 'false', 'pause-when-empty-seconds': -1, 'enforce-secure-profile': 'false',
            'difficulty': 'peaceful',
        }
        (folder / 'server.properties').write_text(''.join(f'{k}={v}\n' for k, v in properties.items()))
        (folder / 'server.toml').write_text('[anticheat]\nenabled = false\n')
        (folder / 'eula.txt').write_text('eula=true\n')
        (folder / 'config').mkdir()
        (folder / 'ops.json').write_text(json.dumps([{
            'uuid': str(lab.offline_uuid('Operator')), 'name': 'Operator', 'level': 4,
            'bypassesPlayerLimit': False}]))

    def start(self, log):
        env = os.environ.copy()
        for variable in ('HORIZON_HOME', 'HORIZON_LAUNCHER_HOME', 'XDG_DATA_HOME', 'XDG_CONFIG_HOME',
                         'HORIZON_LAUNCHER_TRASH', 'HORIZON_LAUNCHER_CLIPBOARD', 'HORIZON_LAUNCHER_DESKTOP'):
            env[variable] = tempfile.mkdtemp(dir=self.folder, prefix=variable.lower() + '-')
        env['HORIZON_NO_AUDIO'] = '1'
        env['HORIZON_TELEMETRY_URL'] = 'off'
        self.server = self.Server([self.args.binary, '--game-dir', self.folder, '--resources', self.args.resources,
                                   '--dedicated', '--nogui'], self.folder, self.folder / log, env)
        self.server.wait_for(self.DONE, 300)

    def stop(self):
        for client in self.clients:
            client.close()
        self.clients = []
        if self.server is not None:
            self.server.stop()
            self.server = None

    def join(self, name):
        client = self.client(self.port, name)
        self.clients.append(client)
        self.server.wait_for(rf'{name} joined the game', 30)
        return client

    def console(self, line, expect, timeout=30):
        """Types a console command and returns the first output line matching `expect`."""
        mark = self.server.count()
        self.server.console(line)
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            for out in self.server.since(mark):
                if re.search(expect, out):
                    return out.split(']: ', 1)[-1].removeprefix('System chat: ')
            time.sleep(0.1)
        raise AssertionError(f'{line}: no {expect!r} in {self.server.since(mark)[-10:]}')

    def log_lines(self):
        path = self.folder / 'logs/chat-guard.log'
        return path.read_text().splitlines() if path.exists() else []


def pause(seconds=1.1):
    """One token of the default rate (5 messages in 5 s) refills in a second."""
    time.sleep(seconds)


def shown(client, since, text):
    line = client.told(text, since)
    print(f'    {client.name} reads: {line}', flush=True)
    return line


def run(args, folder):
    game = Run(args, folder)
    try:
        scenario(game)
    finally:
        game.stop()


def scenario(game):
    game.start('console-1.log')
    game.server.wait_for(r'\[chat_guard\] on, \d+ listed words', 5)
    check(not (game.folder / 'config/chat_guard.toml').exists(), 'on with its defaults, without a config file')

    print('== names')
    refused = game.client(game.port, SLUR_NAME)
    game.clients.append(refused)
    with refused.changed:
        refused.changed.wait_for(lambda: refused.failure is not None, 30)
    print(f'    {refused.failure}', flush=True)
    check("can't join with this name" in str(refused.failure), 'a name holding a slur is refused at login')

    operator, bob = game.join('Operator'), game.join('Bob')
    alice = game.join('Alice')
    mark = alice.mark()
    alice.say('too early')
    shown(alice, mark, 'wait a moment after joining')
    time.sleep(4)

    print('== chat and /msg: a slur is refused, the second mutes')
    mark = bob.mark()
    alice.say('hello everyone')
    bob.heard('hello everyone', mark)
    check(True, 'ordinary chat reaches the others')
    pause()
    mine, theirs, staff = alice.mark(), bob.mark(), operator.mark()
    alice.say(f'you {SLUR}')
    shown(alice, mine, "That message wasn't sent: slurs aren't allowed here. This is a warning.")
    pause(2)
    check(bob.not_heard(SLUR, theirs), 'the slur in chat reaches nobody')
    mine, theirs = alice.mark(), bob.mark()
    alice.command(f'msg Bob you {SLUR}')
    shown(alice, mine, "You're muted for")
    shown(operator, staff, '[Chat Guard]')
    pause(2)
    check(bob.not_heard(SLUR, theirs), 'the slur in /msg reaches nobody')
    check(not any("wasn't sent" in line for line in alice.system_lines(mine)),
          'the mute is the only notice: no second one')
    mine, theirs = alice.mark(), bob.mark()
    alice.say('hello again')
    shown(alice, mine, "You're muted for")
    alice.command('msg Bob are you there')
    pause(2)
    check(bob.not_heard('hello again', theirs) and bob.not_heard('are you there', theirs),
          'a muted player reaches nobody, by chat or /msg')
    listed = game.console('mutelist', r'Alice was muted by')
    print(f'    /mutelist: {listed}')
    check('chat_guard' in listed and 'slurs' in listed, "the mute is in /mutelist, by chat_guard, with its reason")

    print('== a spam burst is refused, then mutes')
    carol = game.join('Carol')
    time.sleep(4)
    lines = ['apples are red', 'bears like honey', 'cats chase mice', 'dogs bark loudly', 'eels swim deep',
             'foxes jump high', 'goats climb hills', 'herons stand still', 'ibises wade slowly', 'jays steal nuts',
             'kites circle over', 'larks sing early']
    mine, theirs = carol.mark(), bob.mark()
    for line in lines:
        carol.say(line)
    shown(carol, mine, 'slow down')
    shown(carol, mine, "You're muted for")
    pause(2)
    got = [line for line in lines if not bob.not_heard(line, theirs)]
    check(5 <= len(got) <= 6, f'of 12 messages at once {len(got)} were sent')
    listed = game.console('mutelist', r'Carol was muted by')
    print(f'    /mutelist: {listed}')
    check('spamming' in listed, 'the spam burst muted Carol for spamming')

    print('== a sign, a book and the temporary ban')
    dave = game.join('Dave')
    game.console('tp Dave 0.5 -60 0.5', 'Teleported Dave')
    game.console('give Dave minecraft:oak_sign', 'Gave 1')
    game.console('give Dave minecraft:writable_book', 'Gave 1')
    time.sleep(4)
    sign = (2, -60, 0)
    mark = dave.mark()
    dave.select(0)
    dave.use_on(2, -61, 0)
    dave.wait(lambda p: p[0] == OPEN_SIGN_EDITOR, mark, 'no sign editor')
    mark = dave.mark()
    dave.sign(sign, ['my shop', SLUR, '', ''])
    shown(dave, mark, "That sign wasn't changed: slurs aren't allowed here.")
    text = game.console('data get block 2 -60 0 front_text.messages', 'has the following block data')
    check('my shop' not in text, 'the refused sign keeps its old, empty text')
    mark = dave.mark()
    dave.use_on(*sign)
    dave.wait(lambda p: p[0] == OPEN_SIGN_EDITOR, mark, 'no sign editor the second time')
    dave.sign(sign, ['my shop', 'open daily', '', ''])
    time.sleep(1)
    text = game.console('data get block 2 -60 0 front_text.messages', 'has the following block data')
    check('my shop' in text and 'open daily' in text, 'a clean sign is written')
    mark = dave.mark()
    dave.book(1, ['a page', f'about {SLUR}'], 'Diary')
    shown(dave, mark, "You're muted for")
    held = game.console('data get entity Dave Inventory', 'has the following entity data')
    check('writable_book' in held and 'written_book' not in held, 'the refused book stays unsigned (2nd hit: muted)')
    mark = dave.mark()
    dave.use_on(*sign)
    dave.wait(lambda p: p[0] == OPEN_SIGN_EDITOR, mark, 'no sign editor for a muted player')
    gone = game.server.count()
    dave.sign(sign, [SLUR, '', '', ''])
    game.server.wait_for(r'Dave lost connection', 30)
    print('    ' + next(l.split(']: ', 1)[-1] for l in game.server.since(gone) if 'lost connection' in l))
    bans = json.loads((game.folder / 'banned-players.json').read_text())
    ban = next(b for b in bans if b['name'] == 'Dave')
    print(f"    banned-players.json: source {ban['source']}, reason {ban['reason']}, "
          f"{ban['created']} -> {ban['expires']}")
    check(ban['source'] == 'chat_guard' and ban['expires'] != 'forever', 'the 3rd hit bans Dave for a day')

    print('== an anvil name: refused, never a hit')
    erin = game.join('Erin')
    game.console('tp Erin 0.5 -60 4.5', 'Teleported Erin')
    game.console('setblock 0 -60 6 minecraft:anvil', 'Changed the block')
    game.console('give Erin minecraft:iron_sword', 'Gave 1')
    time.sleep(4)
    mark = erin.mark()
    erin.use_on(0, -60, 6)
    window = lab_varint(erin.wait(lambda p: p[0] == OPEN_SCREEN, mark, 'the anvil did not open')[1])
    erin.shift_click(window, 30)
    time.sleep(1)
    mark = erin.mark()
    for typed in (SLUR, SLUR + 's', SLUR + ' sword'):
        erin.rename(typed)
        time.sleep(0.3)
    shown(erin, mark, "That name wasn't used")
    erin.shift_click(window, 2)
    time.sleep(1)
    held = game.console('data get entity Erin Inventory', 'has the following entity data')
    check(SLUR not in held, 'the refused name cannot be taken from the anvil')
    erin.rename('Excalibur')
    time.sleep(1)
    erin.shift_click(window, 2)
    time.sleep(1)
    held = game.console('data get entity Erin Inventory', 'has the following entity data')
    check('Excalibur' in held, 'a clean name is used')
    anvil = [line for line in game.log_lines() if ' anvil ' in line]
    check(len(anvil) == 1 and ' hit 0 refused' in anvil[0], 'one log line for the name typed over, with no hit')
    check(not any('Erin was muted' in line for line in game.server.since(0)), 'Erin is not muted')

    print('== addresses, a reload with an own list, /ignore, /chatlock, /slowmode, /clearchat')
    mine = erin.mark()
    erin.say('come to play.example.com')
    shown(erin, mine, "new players can't post links yet")
    (game.folder / 'config/chat_guard').mkdir()
    (game.folder / 'config/chat_guard/soft.txt').write_text('=heck\n')
    (game.folder / 'config/chat_guard.toml').write_text(
        '[join]\nlinks_seconds = 0\n'
        '[words]\nlists = [{ file = "config/chat_guard/soft.txt", action = "censor" }]\n')
    reply = game.console('chatguard reload', 'Chat Guard reloaded')
    print(f'    {reply}')
    pause()
    mine, theirs = erin.mark(), bob.mark()
    erin.say('join play (dot) example (dot) com')
    shown(erin, mine, "advertising isn't allowed here")
    pause()
    erin.say('oh heck no')
    bob.heard('oh *** no', theirs)
    check(bob.not_heard('example', theirs), 'a disguised address is refused and a censored word is starred')

    mine = bob.mark()
    bob.command('ignore Erin')
    shown(bob, mine, "You won't see Erin's messages")
    pause()
    theirs, ops = bob.mark(), operator.mark()
    erin.say('can anyone see this')
    operator.heard('can anyone see this', ops)
    pause(2)
    check(bob.not_heard('can anyone see this', theirs), 'an ignored player is not heard by who ignores them')
    mine, theirs = erin.mark(), bob.mark()
    erin.command('msg Bob psst over here')
    shown(erin, mine, "Bob isn't accepting your messages")
    bob.command('unignore Erin')
    shown(bob, theirs, 'You see Erin')

    game.console('chatlock', 'Chat is locked')
    mine, ops = erin.mark(), bob.mark()
    pause()
    erin.say('while locked')
    shown(erin, mine, 'chat is locked')
    operator.say('staff still talk')
    bob.heard('staff still talk', ops)
    game.console('chatlock', 'Chat is open again')
    game.console('slowmode 30', 'one message every 30 s')
    # Bob has not spoken yet; whoever spoke in the last 30 s already has to wait.
    mine, theirs = bob.mark(), operator.mark()
    bob.say('first under slow mode')
    operator.heard('first under slow mode', theirs)
    pause()
    bob.say('second under slow mode')
    shown(bob, mine, 'slow mode is on')
    game.console('slowmode 0', 'Slow mode is off')
    theirs = bob.mark()
    operator.command('clearchat')
    shown(bob, theirs, 'Chat was cleared.')
    check(bob.system_lines(theirs).count('') >= 100, '/clearchat sends 100 blank lines')

    print('== a restart')
    game.stop()
    game.start('console-2.log')
    for name, reason in (('Alice', 'slurs'), ('Carol', 'spamming')):
        listed = game.console('mutelist', rf'{name} was muted by')
        print(f'    /mutelist: {listed}')
        check('chat_guard' in listed and reason in listed, f"{name}'s mute is kept over the restart")
    alice, bob = game.join('Alice'), game.join('Bob')
    time.sleep(4)
    mine, theirs = alice.mark(), bob.mark()
    alice.say('after the restart')
    shown(alice, mine, "You're muted for")
    pause(2)
    check(bob.not_heard('after the restart', theirs), 'Alice is still muted')
    game.console('unmute Alice', 'Unmuted Alice')
    pause()
    theirs, mine = bob.mark(), alice.mark()
    alice.say('thank you')
    bob.heard('thank you', theirs)
    check(True, '/unmute lifts the mute')

    print('== logs/chat-guard.log (the typed text left out)')
    for line in game.log_lines():
        print('    ' + line.split(': ', 1)[0].replace(SLUR_NAME, '<that name>'))


def lab_varint(data):
    value = shift = 0
    for byte in data:
        value |= (byte & 0x7f) << shift
        shift += 7
        if byte < 128:
            return value
    raise ValueError('short VarInt')


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ('engine', 'binary', 'resources', 'out'):
        parser.add_argument(f'--{name}', type=lambda p: Path(p).resolve(), required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(prefix='chat-guard-', dir=args.out))
    print(f'server folder: {folder}', flush=True)
    run(args, folder)
    print('PASS')


if __name__ == '__main__':
    main()
