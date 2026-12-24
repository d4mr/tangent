"""Who ends up with the account when an owner (o) and an attacker (x) hold different proofs.
P password  R recovery key  D signed-in device  E email inbox  K device signed out now, but used for a week before
Every reachable state is explored, so this covers action sequences of any length. All of it happens within one week:
no waiting period ends. Run with a rule's name to break that rule on purpose; run with 'all' to break each in turn."""
import itertools, sys
from collections import namedtuple
S = namedtuple('S', 'p q r e d n k hold key erase pend')     # p..k are sets of people. q: who knows the password from before this week's changes
F, BAD = frozenset, ''
def moves(s, w):
    P, R, E, D, me = w in s.p, w in s.r, w in s.e, w in s.d, F(w)
    K = w in s.k and not D
    new = lambda d: (s.n | ({w} if w in d and w not in s.k else set())) & d
    q = s.p if s.q is None or BAD == 'undo_to_last_password' else s.q
    def to(**c):
        t = s._replace(**c); t = t._replace(n=t.n & t.d)
        return t._replace(pend=None) if t.pend and t.pend not in t.d else t
    if P and not D and (E or R or K or BAD == 'password_alone'): yield 'sign in', to(d=s.d | me, n=new(s.d | me), erase=False)
    if P and D:
        yield 'change password', to(p=me, q=q)
        yield 'change password and sign out the rest', to(p=me, q=q, d=me)
    if R + D + E >= 2 or R and K or BAD == 'signed_out_device_counts' and K and E:
        yield 'reset password', to(p=me, q=q, d=me, n=new(me), hold=True, erase=False)
    if s.q and w in s.q and (R or E and (D or K)) and BAD != 'no_undo':
        yield 'undo', to(p=me, q=None, d=me, n=new(me), hold=False, erase=False)
    if P and D and (not s.hold or BAD == 'resets_do_not_wait') and (w not in s.n or BAD == 'new_devices_do_not_wait' or R and BAD == 'recovery_key_skips_wait'):
        if E or R:
            yield 'new recovery key', to(r=me)
            yield 'change email', to(e=me)
            yield 'new master key', S(me, None, me, s.e, me, F(), me, False, 1, False, None)
        else: yield 'ask to replace recovery key or email', to(pend=w)
    if E: yield 'ask to erase by email', to(erase=True, d=F())
    if P and D: yield 'ask to erase', to(erase=True)
    if D and s.erase: yield 'keep the account', to(erase=False)
    if (D or E) and s.pend: yield 'cancel the request', to(pend=None)
    if E or P and D or BAD == 'any_device_signs_out_others' and D:
        for z in s.d - me: yield 'sign out ' + z, to(d=s.d - {z})
def reach(s, w, memo):
    if (s, w) not in memo:
        found, todo = {s: ()}, [s]
        for a in todo:
            for name, b in moves(a, w):
                if b not in found: found[b] = found[a] + (name,); todo.append(b)
        memo[s, w] = found
    return memo[s, w]
class Game:
    def __init__(g): g.memo, g.won, g.ok = {}, {}, {}
    def control(g, s): return 'o' in s.d and 'x' not in s.d and not s.erase and s.pend != 'x'
    def safe(g, s):                     # whatever he does from here he stays out, and the owner can always get back to this point
        if s not in g.ok:
            after = reach(s, 'x', g.memo)
            g.ok[s] = g.control(s) and all('x' not in t.d for t in after) and all(any(g.control(u) for u in reach(t, 'o', g.memo)) for t in after)
        return g.ok[s]
    def solve(g, start):                # states from which the owner wins although the attacker may do anything after each step
        todo, seen = [start], {start}
        for s in todo:
            for t in [t for w in 'ox' for _, t in moves(s, w)]:
                if t not in seen: seen.add(t); todo.append(t)
        win = {s for s in seen if g.safe(s)}
        while True:
            more = {s for s in seen - win if any(all(u in win for u in reach(t, 'x', g.memo)) for _, t in moves(s, 'o'))}
            if not more: return win
            win |= more
    def result(g, o, x):
        s = begin(o, x); his = reach(s, 'x', g.memo); win = g.solve(s)
        calm = lambda a: any(g.safe(u) for u in reach(a, 'o', g.memo))
        return 'yes' if all(a in win for a in his) else 'race' if all(map(calm, his)) else 'first' if calm(s) else 'no'
def begin(o, x):
    has = lambda c: F(w for w, h in (('o', o), ('x', x)) if c in h)
    return S(has('P'), None, has('R'), has('E'), has('D'), F(), has('D') | has('K'), False, 0, False, None)
SETS = sorted({''.join(c for c in 'PRDKE' if c in a + b) for a in map(''.join, itertools.chain(*(itertools.combinations('PRE', n) for n in range(4)))) for b in ('', 'D', 'K')} - {''}, key=lambda s: (len(s), s))
def table(owners=SETS, attackers=SETS):
    g = Game(); return {(o, x): g.result(o, x) for o in owners for x in attackers}
def damage(x):
    f = reach(begin('PRDE', x), 'x', {}); say = lambda test: ' > '.join(min((p for s, p in f.items() if test(s)), key=len, default=('never',))) or 'already'
    return say(lambda s: 'x' in s.d), say(lambda s: s.key), say(lambda s: s.r == F('x') or s.e == F('x'))
if __name__ == '__main__':
    print('What an attacker can do within the week. Erasing an account always takes longer than that.')
    print('  %-6s%-34s%-34s%s' % ('has', 'read the data', 'replace the master key', 'replace the recovery key or email'))
    for x in SETS: print('  %-6s%-34s%-34s%s' % ((x,) + damage(x)))
    base = table()
    print('\nDoes the owner (across) end up with the account although the attacker (down) went first?')
    print('yes = whatever the attacker does in between   race = if not disturbed for a few steps   first = only by acting before him   no = not at all')
    print('  %-6s' % '' + ''.join('%-6s' % o for o in SETS))
    for x in SETS: print('  %-6s' % x + ''.join('%-6s' % base[o, x] for o in SETS))
    if sys.argv[1:] == ['all']:
        order = ('no', 'first', 'race', 'yes'); was = {x: damage(x) for x in SETS}
        for BAD in 'password_alone signed_out_device_counts no_undo undo_to_last_password resets_do_not_wait new_devices_do_not_wait recovery_key_skips_wait any_device_signs_out_others'.split():
            now = table(); worse = [k for k in base if order.index(now[k]) < order.index(base[k])]
            more = [x for x in SETS if sum(v == 'never' for v in damage(x)) < sum(v == 'never' for v in was[x])]
            print('broken on purpose, %-28s worse for the owner in %3d cases, e.g. %s; attackers who can do more: %s' % (BAD, len(worse), worse[:1], ' '.join(more) or 'none'))
