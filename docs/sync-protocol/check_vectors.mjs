// Checks vectors.json with Node's own cryptography, written from the specification alone. node check_vectors.mjs
import { argon2Sync, createCipheriv, createDecipheriv, createHash, createHmac, hkdfSync } from 'node:crypto'
import { readFileSync } from 'node:fs'

const v = JSON.parse(readFileSync(new URL('vectors.json', import.meta.url)))
const bytes = text => Buffer.from(text, 'base64url')
const u16 = n => { const b = Buffer.alloc(2); b.writeUInt16BE(n); return b }
const u32 = n => { const b = Buffer.alloc(4); b.writeUInt32BE(n); return b }
const hkdf = (key, salt, label) => Buffer.from(hkdfSync('sha256', key, salt, label, 32))
const seal = (key, context, text, nonce) => {
  const c = createCipheriv('aes-256-gcm', key, nonce).setAAD(context)
  return Buffer.concat([nonce, c.update(text), c.final(), c.getAuthTag()])
}
const opens = (key, context, sealed) => {
  const d = createDecipheriv('aes-256-gcm', key, sealed.subarray(0, 12)).setAAD(context).setAuthTag(sealed.subarray(-16))
  try { return Buffer.concat([d.update(sealed.subarray(12, -16)), d.final()]) } catch { return null }
}
let failed = 0, done = 0
const same = (what, mine, theirs) => { done++; if (!mine.equals(bytes(theirs))) { failed++; console.log('differs:', what) } }
const yes = (what, ok) => { done++; if (!ok) { failed++; console.log('wrong:', what) } }

const account = bytes(v.account), master = bytes(v.master.key), number = u32(v.master.number)
const ids = hkdf(master, '', 'tangent-sync/1/ids')
same('ID key', ids, v.master.id_key)
same('key proof', hkdf(master, '', 'tangent-sync/1/key-proof'), v.master.key_proof)

for (const p of v.passwords) {
  const message = Buffer.from(p.password.normalize('NFC'))
  const stretched = argon2Sync('argon2id', { message, nonce: bytes(p.salt), parallelism: p.lanes, tagLength: 32, memory: p.memory, passes: p.passes })
  same('password login', hkdf(stretched, '', 'tangent-sync/1/password/login'), p.login)
  const context = Buffer.concat([Buffer.from('tangent-sync/1/lock/password'), account, number, bytes(p.salt), u32(p.memory), u32(p.passes), u32(p.lanes)])
  same('password lock', seal(hkdf(stretched, '', 'tangent-sync/1/password/lock'), context, master, bytes(p.lock.nonce)), p.lock.sealed)
}

const r = v.recovery, letters = '0123456789ABCDEFGHJKMNPQRSTVWXYZ'
const bits = b => [...b].map(x => x.toString(2).padStart(8, '0')).join('')
const all = bits(bytes(r.bytes)) + bits(createHash('sha256').update(bytes(r.bytes)).digest()).slice(0, 20)
yes('recovery key text', all.match(/.{5}/g).map(x => letters[parseInt(x, 2)]).join('').match(/.{4}/g).join('-') === r.text)
same('recovery login', hkdf(bytes(r.bytes), '', 'tangent-sync/1/recovery/login'), r.login)
const recoveryContext = Buffer.concat([Buffer.from('tangent-sync/1/lock/recovery'), account, number])
same('recovery lock', seal(hkdf(bytes(r.bytes), '', 'tangent-sync/1/recovery/lock'), recoveryContext, master, bytes(r.lock.nonce)), r.lock.sealed)

const oldContext = Buffer.concat([Buffer.from('tangent-sync/1/old-key'), account, u32(v.old_key.number)])
same('old key', seal(hkdf(master, '', 'tangent-sync/1/old-keys'), oldContext, bytes(v.old_key.key), bytes(v.old_key.sealed.nonce)), v.old_key.sealed.sealed)

for (const { contents, nonce, record } of v.records) {
  const c = JSON.parse(contents), text = Buffer.from(contents)
  const parts = [c.kind, c.profile, c.name].flatMap(x => [u32(Buffer.byteLength(x)), Buffer.from(x)])
  const id = createHmac('sha256', ids).update(Buffer.concat(parts)).digest().subarray(0, 16)
  same('record ID', id, record.id)
  const size = text.length > 4096 ? Math.ceil(text.length / 4096) * 4096 : Math.max(128, 2 ** Math.ceil(Math.log2(text.length)))
  const key = hkdf(master, id, 'tangent-sync/1/record')
  const context = days => Buffer.concat([Buffer.from('tangent-sync/1/record'), account, id, u16(days)])
  same('record', seal(key, context(record.days), Buffer.concat([text, Buffer.alloc(size - text.length, ' ')]), bytes(nonce)), record.sealed)
  const changed = bytes(record.sealed); changed[20] ^= 1
  yes('a changed record must not open', opens(key, context(record.days), changed) === null)
  yes('a record must not open with other days', opens(key, context(record.days + 1), bytes(record.sealed)) === null)
  yes('a record opens', JSON.parse(opens(key, context(record.days), bytes(record.sealed))).name === c.name)
  yes('the server sees nothing else', Object.keys(record).sort().join() === 'days,id,sealed')
}
console.log(failed ? `${failed} of ${done} checks failed` : `all ${done} checks passed`)
process.exit(failed ? 1 : 0)
