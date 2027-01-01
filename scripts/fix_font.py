"""清掉字体里每个点的“轮廓重叠”标记(第 6 位)，浏览器的字体检查不接受它。大小和轮廓都不变。

用法：python3 scripts/fix_font.py <原字体> <新字体>，两个可以是同一个文件。
"""
import struct, sys
src, dst = sys.argv[1:3]
d = bytearray(open(src, 'rb').read())
n = struct.unpack('>H', d[4:6])[0]
t = {bytes(d[12+16*i:16+16*i]): (12+16*i, *struct.unpack('>II', d[20+16*i:28+16*i])) for i in range(n)}
long = struct.unpack('>h', d[t[b'head'][1]+50:t[b'head'][1]+52])[0]
count = struct.unpack('>H', d[t[b'maxp'][1]+4:t[b'maxp'][1]+6])[0]
at, glyf = t[b'loca'][1], t[b'glyf'][1]
loca = [struct.unpack('>I', d[at+4*i:at+4*i+4])[0] if long else 2*struct.unpack('>H', d[at+2*i:at+2*i+2])[0] for i in range(count+1)]
cleared = 0
for a, b in zip(loca, loca[1:]):
    if a == b: continue
    p = glyf + a
    contours = struct.unpack('>h', d[p:p+2])[0]
    if contours <= 0: continue
    p += 10
    points = struct.unpack('>H', d[p+2*contours-2:p+2*contours])[0] + 1
    p += 2*contours
    p += 2 + struct.unpack('>H', d[p:p+2])[0]
    seen = 0
    while seen < points:
        if d[p] & 0x40: d[p] &= ~0x40 & 0xff; cleared += 1
        seen += 1
        if d[p] & 8: p += 1; seen += d[p]
        p += 1
def total(b): b = bytes(b) + b'\0' * (-len(b) % 4); return sum(struct.unpack(f'>{len(b)//4}I', b)) & 0xffffffff
entry, off, size = t[b'glyf']
d[entry+4:entry+8] = struct.pack('>I', total(d[off:off+size]))
h = t[b'head'][1]
d[h+8:h+12] = b'\0\0\0\0'
d[h+8:h+12] = struct.pack('>I', (0xB1B0AFBA - total(d)) & 0xffffffff)
open(dst, 'wb').write(d)
print('清掉', cleared, '处；大小不变', len(d))
