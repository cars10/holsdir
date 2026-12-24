// Content for the files on offer: archives made with the image's 7-Zip, a real video, containers.
import { execFileSync } from 'node:child_process'
import { createCipheriv, randomBytes } from 'node:crypto'
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'

export const VIDEO = '/e2e/fixtures/video.mkv'
export const video = () => readFileSync(VIDEO)
export const bytes = (n: number) => randomBytes(n)
export const MB = 1 << 20

/** Real RAR volumes: 7-Zip can't make them. */
export const rar = (path: string) => readFileSync(`/e2e/fixtures/rar/${path}`)

/** Packs `files` (path → content); returns the archive's files by name, several with `volumes`. */
export function pack(name: string, files: Record<string, Buffer | string>, options: { password?: string; volumes?: string; compress?: boolean } = {}) {
  const dir = mkdtempSync('/tmp/pack-')
  const [src, out] = [join(dir, 'src'), join(dir, 'out')]
  mkdirSync(out)
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(src, path)), { recursive: true })
    writeFileSync(join(src, path), content)
  }
  const flags = [options.compress ? '-mx9' : '-mx0']
  if (options.password) flags.push(`-p${options.password}`)
  if (options.password && name.endsWith('.7z')) flags.push('-mhe=on')
  if (options.volumes) flags.push(`-v${options.volumes}`)
  execFileSync('7z', ['a', ...flags, join(out, name), '.'], { cwd: src })
  const made = Object.fromEntries(readdirSync(out).sort().map((f) => [f, readFileSync(join(out, f))]))
  rmSync(dir, { recursive: true })
  return made
}
/** The same for a single archive. */
export const packOne = (name: string, files: Record<string, Buffer | string>, options?: { password?: string; compress?: boolean }) => pack(name, files, options)[name]!

/** A tar whose one entry has any `path`, `../` included: archivers refuse to make those. */
export function tar(path: string, content: string) {
  const header = Buffer.alloc(512)
  header.write(path, 0)
  header.write('0000644\0', 100)
  header.write('0000000\0', 108)
  header.write('0000000\0', 116)
  header.write(content.length.toString(8).padStart(11, '0') + '\0', 124)
  header.write('00000000000\0', 136)
  header.write('        0', 148)
  header.write('ustar\0' + '00', 257)
  header.write(header.reduce((a, b) => a + b, 0).toString(8).padStart(6, '0') + '\0 ', 148)
  const body = Buffer.alloc(Math.ceil(content.length / 512) * 512)
  body.write(content)
  return Buffer.concat([header, body, Buffer.alloc(1024)])
}

/** A small zip that claims to unpack to 4 GB per file. */
export function bomb(files: number) {
  const zip = packOne('bomb.zip', Object.fromEntries(Array.from({ length: files }, (_, i) => [`${i}.bin`, 'x'.repeat(100)])), { compress: true })
  // The unpacked size is in each file's own header and in the directory at the end.
  for (const [signature, at] of [['PK\x03\x04', 22], ['PK\x01\x02', 24]] as const) {
    for (let i = zip.indexOf(signature); i >= 0; i = zip.indexOf(signature, i + 4)) zip.writeUInt32LE(0xfffffff0, i + at)
  }
  return zip
}

const aes = (key: Buffer, iv: Buffer, data: Buffer) => {
  const padded = Buffer.concat([data, Buffer.alloc((16 - (data.length % 16)) % 16)])
  return createCipheriv('aes-128-cbc', key, iv).setAutoPadding(false).update(padded)
}
const b64 = (s: string | Buffer) => Buffer.from(s).toString('base64')

/** A DLC container as JDownloader writes it. The key service here answers with the key's end. */
export function dlc(packages: Record<string, string[]>) {
  const xml = Object.entries(packages).map(([name, urls]) => `<package name="${b64(name)}">${urls.map((u) => `<file><url>${b64(u)}</url></file>`).join('')}</package>`)
  const key = Buffer.from('0123456789abcdef')
  const payload = aes(key, key, Buffer.from(b64(`<dlc><content>${xml.join('')}</content></dlc>`)))
  const rc = b64(aes(Buffer.from('cb99b5cbc24db398'), Buffer.from('9bc24cb995cb8db3'), key))
  return Buffer.from(b64(payload) + 'K'.repeat(64) + rc)
}

/** The form a link site posts for encrypted Click'n'Load. */
export function clicknload(urls: string[]) {
  const key = Buffer.from('fedcba9876543210')
  return { crypted: b64(aes(key, key, Buffer.from(urls.join('\r\n')))), jk: `function f(){ return '${key.toString('hex')}';}` }
}

export function crc32(data: Buffer) {
  let c = ~0
  for (const byte of data) {
    c ^= byte
    for (let i = 0; i < 8; i++) c = (c >>> 1) ^ (c & 1 ? 0xedb88320 : 0)
  }
  return (~c >>> 0).toString(16).padStart(8, '0')
}
