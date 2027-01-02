"""Random histories of the sync rules: two computers, a phone that knows only part of the data, and devices that join later.
Anything can be interrupted at any point. At the end all devices must agree and no edit may be lost or undone.
  python3 sync_rules.py 100000      then breaks each rule on purpose, which should make it fail"""
import random, sys, time
LIFE, OLD, MARGIN = 300, 60, 25            # item 5 is like history: it ends by itself after LIFE. Uploads older than OLD get merged
JUNK, BAD = 'junk', None                   # junk: a record that doesn't open
# Joining devices bring passwords under IDs 0, 1 and 2. A copy has a stable ID for each name and value.
def password_copy(i, value): return 100 + 3 * value + i
class Server:                              # a log of uploads. It can't read records, only their IDs and how long to keep them
    def __init__(s): s.store, s.key, s.n, s.log = 1, 1, 0, []
    def keep(s, now): s.log = [(n, t, [e for e in recs if not e[1] or t + e[1] > now]) for n, t, recs in s.log]
    def merge(s, now):                     # only the newest of each ID among old uploads stays, under its own number
        last = {e[0]: n for n, t, recs in s.log if t < now - OLD for e in recs}
        s.log = [(n, t, [e for e in recs if t >= now - OLD or last[e[0]] == n]) for n, t, recs in s.log]
    def download(s, store, after, limit):
        if store != s.store: return None
        new = [u for u in s.log if u[0] > after]; page = new[:limit]
        return page, (page[-1][0] if len(new) > limit else s.n), len(new) > limit
    def upload(s, store, key, seen, recs, now):
        if store != s.store or key != s.key or (seen != s.n and BAD != 'never_refuse'): return None
        s.n += 1; s.log.append((s.n, now, recs)); return s.n
    def replace(s, store, seen, recs, key, now, name):
        if (store != s.store or seen != s.n) and BAD != 'replace_unchecked': return False
        if key <= s.key or not recs and s.log: return False        # there's no reason for another store under the same key, or for an empty one
        s.store, s.key, s.n, s.log = name, key, 1, [(1, now, recs)]; return True
class World:
    def __init__(w, seed):
        w.g, w.now, w.s, w.key, w.names = random.Random(seed), 10, Server(), 1, 1
        w.faults, w.late, w.made, w.sent, w.replaced, w.joined, w.gone = True, [], [], set(), {}, [], set()
        w.devices = [Device(w, w.g.choice((-7, 0, 0, 5))) for _ in range(3)]; w.devices[2].phone = True
    def name(w): w.names += 1; return w.names
def entry(i, r, fmt): return i, (LIFE + MARGIN if i == 5 else 60 if BAD == 'deletions_expire' and r[1] is None else 0), r, 1 if r[1] is None else fmt
class Device:
    def __init__(d, w, skew, own=None):
        d.w, d.skew, d.store, d.seen, d.phone, d.fmt = w, skew, 0, 0, False, 1
        d.copy, d.wait, d.newer, d.reread = {i: (0, v) for i, v in (own or {}).items()}, set(), {}, False    # never synced: edit time 0
        d.job = d.run()
    def update(d):                                                 # only another format needs a full read. No version can read junk
        if d.fmt == 1: d.fmt = 2; d.reread = d.reread or BAD != 'no_reread_after_update'
    def knows(d, i): return not d.phone or i < 3
    def edit(d, i, v):
        old, t = d.copy.get(i), d.w.now + d.skew
        if old and BAD != 'plain_clock': t = max(t, old[0] + 1)
        if old: d.w.replaced.setdefault((i, old), []).append((d, (t, v)))
        d.copy[i] = r = (t, v); d.wait.add(i); d.w.made.append((d, i, r))
    def tidy(d):                                                   # what has ended by itself is removed, not sent again
        if 5 in d.copy and d.copy[5][0] + LIFE <= d.w.now + d.skew: del d.copy[5]; d.wait.discard(5)
    def take(d, i, r, fmt):                                        # the one merge rule
        if fmt > d.fmt and BAD != 'fight_newer_format': d.newer[i] = fmt; return
        if fmt > d.fmt: r = JUNK
        d.newer.pop(i, None)
        if not d.knows(i): return
        mine = d.copy.get(i)
        if r == JUNK and BAD == 'trust_junk': d.copy.pop(i, None); d.wait.discard(i); return
        if r == JUNK:
            if mine and BAD != 'ignore_junk': d.wait.add(i)
            return
        if mine is None or r[0] > mine[0] or r[0] == mine[0] and BAD != 'ties_keep_own' or BAD == 'server_wins': d.copy[i] = r; d.wait.discard(i)
        elif r != mine: d.wait.add(i)
        else: d.wait.discard(i)
    def everything(d):                                             # the server's whole store, and nothing else. What the device has besides is sent later
        all = {}
        for n, t, recs in d.w.s.log:
            for i, k, r, f in recs:
                if r != JUNK: all[i] = (i, k, r, f)
        return list(all.values())
    def run(d):
        w, s, g = d.w, d.w.s, d.w.g
        while True:
            d.tidy()
            if d.store != s.store or d.reread or (BAD != 'no_check' and w.faults and g.random() < .02):     # read everything again
                if BAD == 'forget_unfinished_reread': d.reread = False
                store, after, more, there = s.store, 0, True, {}
                if BAD == 'same_store' and d.store and not d.reread: d.store = store; continue
                while more:
                    got = s.download(store, after, g.choice((1, 2, 9))); yield 'busy'
                    if got is None: break
                    page, after, more = got
                    for n, t, recs in page:
                        for i, k, r, f in recs: there[i] = (r, f)
                if got is None: d.reread = True; continue
                d.reread = False
                never = {i: r for i, r in d.copy.items() if r[0] == 0}
                d.newer = {}
                for i, (r, f) in there.items(): d.take(i, r, f)
                for i, r in never.items():                         # joining: the account's value wins, ours is saved next to it
                    r2 = there.get(i, (JUNK, 0))[0]
                    copy = password_copy(i, r[1])
                    saved = there.get(copy, (JUNK, 0))[0]
                    if BAD == 'join_stamps_now': d.copy[i] = (w.now + d.skew, r[1]); d.wait.add(i)
                    elif r2 != JUNK and r2[1] is None and saved != JUNK and saved[1] == r[1]: continue
                    elif r2 == JUNK or r2[1] is None: d.copy[i] = r; d.edit(i, r[1])
                    elif r2[1] != r[1] and i in d.copy and copy not in there and BAD != 'join_drops': d.edit(copy, r[1])
                for i in [i for i in d.copy if i not in there and i not in d.wait]:
                    if BAD == 'missing_means_deleted': del d.copy[i]
                    else: d.wait.add(i)
                d.store, d.seen = store, after; continue
            got = s.download(d.store, d.seen, g.choice((1, 2, 9))); yield 'busy'
            if got is None or (w.faults and g.random() < .1): continue
            page, after, more = got
            for n, t, recs in page:
                for i, k, r, f in recs: d.take(i, r, f)
            d.seen = after
            if more: continue
            if s.key < w.key:                                      # an old backup came back: put it under the current key
                store, seen, every = d.store, d.seen, d.everything(); yield 'busy'
                s.replace(store, seen, every, w.key, w.now, w.name()); continue
            ids = sorted(d.wait - set(d.newer))
            if not ids or s.key < w.key: yield 'idle'; continue
            sent, store, seen, key = [entry(i, d.copy[i], d.fmt) for i in g.sample(ids, g.randint(1, len(ids)))], d.store, d.seen, w.key
            yield 'busy'
            if w.faults and g.random() < .1: w.late.append((store, key, seen, sent)); continue      # it arrives much later
            n = s.upload(store, key, seen, sent, w.now)
            if n: w.sent.update((i, r) for i, k, r, f in sent)
            yield 'busy'
            if not n or (w.faults and g.random() < .15): continue                                   # refused, or the answer got lost
            for i, k, r, f in sent:
                if d.copy.get(i) == r or BAD == 'forget_newer_edit': d.wait.discard(i)
            d.seen = n
def history(seed):
    w = World(seed); g, s, v = w.g, w.s, 0
    backup, switch, lost = None, None, False
    def deliver(u):
        if s.upload(*u, w.now): w.sent.update((i, r) for i, k, r, f in u[3])
    for step in range(g.randint(30, 160)):
        w.now += g.randint(0, 3); s.keep(w.now); d = g.choice(w.devices); p = g.random()
        if p < .22: v += 1; i = g.randrange(6 if not d.phone else 3); d.edit(i, None if g.random() < .3 else v)
        elif p < .88: next(d.job)
        elif p < .90: d.job = d.run()                                                          # quit in the middle
        elif p < .91 and w.late: deliver(w.late.pop(g.randrange(len(w.late))))
        elif p < .925: backup = (s.key, s.n, list(s.log))
        elif p < .93 and backup and not lost: s.store, (s.key, s.n, s.log) = w.name(), backup                # restored from a backup, however old
        elif p < .94: s.merge(w.now)
        elif p < .95 and s.key == w.key and d.store == s.store and d.seen == s.n and d.wait <= set(d.newer): switch = (s.store, s.n, d.everything())
        elif p < .955 and switch and s.key == w.key:                                           # a new master key
            if s.replace(*switch, w.key + 1, w.now, w.name()): w.key += 1
            switch = None
        elif p < .963:                                                                         # the server loses a record, or a stolen login overwrites it
            top = {}
            for u in s.log:
                for e in u[2]:
                    if e[2] != JUNK: top[e[0]] = max(top.get(e[0], 0), e[2][0])
            held = [(u, e) for u in s.log for e in u[2] if e[2] != JUNK and any(e[0] in x.copy and x.copy[e[0]][0] >= top[e[0]] for x in w.devices)]     # never the last copy
            if held:
                u, e = g.choice(held); w.gone.add('damage')
                if g.random() < .5: u[2].remove(e)
                else: s.upload(s.store, s.key, s.n, [(e[0], e[1], JUNK, 1)], w.now)
        elif p < .970 and len(w.devices) < 5:                                                  # someone signs in on a device with its own data
            own = {}
            for i in g.sample(range(3), 2): v += 1; own[i] = v
            new = Device(w, g.choice((-7, 0, 5)), own); w.devices.append(new); w.joined += [(new, i, x) for i, x in own.items()]
        elif p < .978: d.update(); d.job = d.run()                                             # the app updates itself on one device
        elif p < .982 and d.phone: d.phone, d.reread = False, BAD != 'no_reread_after_update'; d.job = d.run()   # and learns the rest of the data
        elif p < .987: w.now += g.choice((50, 400, 2000))                                      # nothing happens for a long time
        elif p < .990 and len(w.devices) > 2 and not w.gone and not lost and not backup: w.devices.remove(d); lost = True
    w.faults = False; g.shuffle(w.late)
    for d in w.devices: d.job = d.run()
    for u in w.late: deliver(u)
    def settle():
        for lap in range(60):
            for d in w.devices:
                for _ in range(400):
                    if next(d.job) == 'idle': break
            if all(d.wait <= set(d.newer) and d.seen == s.n and d.store == s.store for d in w.devices): return True
    n = s.n, s.store
    if not settle(): return 'never settles'
    if w.gone:                                                                                 # damage is only found by the monthly check
        for d in w.devices: d.reread = BAD != 'no_check'
        if not settle(): return 'never settles'
    for d in w.devices:
        d.update()
    if not settle(): return 'never settles'
    s.merge(w.now); live = {}
    for n, t, recs in s.log:
        for i, k, r, f in recs: live[i] = r
    if any(r == JUNK and i != 5 for i, r in live.items()): return 'junk left behind'
    ended = lambda i, r: i == 5 and r[0] + LIFE <= w.now + 2 * MARGIN
    show = lambda c, d: {i: r for i, r in c.items() if r != JUNK and r[1] is not None and d.knows(i) and not ended(i, r)}
    for d in w.devices:
        if show(d.copy, d) != show(live, d): return 'devices differ'
    best = {}
    for d, i, r in w.made:
        if d in w.devices or (i, r) in w.sent:
            if i not in best or r[0] > best[i][0]: best[i] = (r[0], {r[1]})
            elif r[0] == best[i][0]: best[i][1].add(r[1])
    undone = lambda i, r: any(d in w.devices or (i, new) in w.sent for d, new in w.replaced.get((i, r), []))
    for i, (t, values) in best.items():
        f = live.get(i)
        if i == 5 and (t + LIFE <= w.now + 2 * MARGIN): continue
        if f and undone(i, f): return 'an edit was undone'
        if f and f[0] == t and f[1] in values: continue
        if f is None and values == {None}: continue
        return 'a deleted item came back' if values == {None} else 'an edit was lost'
    for d, i, x in w.joined:
        if d not in w.devices: continue
        if x in [r[1] for r in live.values()] or (i, (0, x)) in w.replaced or any(k[1][1] == x for k in w.replaced if k[1] != JUNK): continue
        return "a joining device's own data was lost"
def place(items):                                                  # item: (parent or None, order, deleted). Returns what is shown where
    where = {}
    for i in items:
        if items[i][2]: continue
        at, path = items[i][0], [i]
        while at in items and at not in path and items[at][2]: path.append(at); at = items[at][0]       # a deleted folder: go to where it was
        where[i] = at if at in items and not items[at][2] else None
    for i in sorted(where):                                        # folders inside each other: the one with the highest name goes to the top level
        path, at = [i], where[i]
        while at is not None and at not in path: path.append(at); at = where[at]
        if at is not None: loop = path[path.index(at):]; where[max(loop)] = None
    return {p: sorted((i for i in where if where[i] == p), key=lambda i: (items[i][1], i)) for p in set(where.values())}
def folders(seed):
    g = random.Random(seed); n = g.randint(1, 9); items = {i: (g.choice([None, *range(n + 2)]), g.choice('abc'), g.random() < .3) for i in range(n)}
    shown = place(items); other = place(dict(g.sample(list(items.items()), n)))
    if shown != other: return 'two devices show different trees'
    seen, todo = [], [None]
    for p in todo: seen += shown.get(p, []); todo += shown.get(p, [])
    if sorted(seen) != [i for i in items if not items[i][2]]: return 'an item is not shown exactly once'
def trial(bad, runs, check=history):
    global BAD; BAD, found = bad, {}
    for k in range(runs):
        why = check(k)
        if why: found.setdefault(why, []).append(k)
    return found
if __name__ == '__main__':
    t, runs = time.time(), int(sys.argv[1]) if len(sys.argv) > 1 else 20000; f = trial(None, runs)
    print('as designed: %d histories,' % runs, {k: (len(v), v[:3]) for k, v in f.items()} or 'none failed', '%.0fs' % (time.time() - t), flush=True)
    print('folders: %d random trees,' % runs, {k: (len(v), v[:3]) for k, v in trial(None, runs, folders).items()} or 'none failed')
    for bad in ('never_refuse server_wins plain_clock ties_keep_own forget_newer_edit same_store missing_means_deleted deletions_expire replace_unchecked no_check '
                'trust_junk ignore_junk fight_newer_format no_reread_after_update forget_unfinished_reread join_stamps_now join_drops').split():
        print('  broken on purpose, %-24s' % bad, {k: len(v) for k, v in trial(bad, 8000).items()} or 'NOT CAUGHT', flush=True)
