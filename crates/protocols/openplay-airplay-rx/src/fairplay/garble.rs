//! Port of `garble` in `third_party/uxplay/lib/playfair/hand_garble.c`
//! (PlayFair by EstebanKubata, GPL; UxPlay 1.73.7).
//!
//! Statement for statement, in the C's order. How the C's arithmetic is kept:
//!
//! - Every value is a `Wrapping<u32>`. The C mixes `int` (bytes promoted) and
//!   `unsigned int` (A..Z, tmp); for `+ - * & | ^ ~ <<` the low 32 bits are
//!   the same either way, and the C's signed overflows wrap on every compiler
//!   UxPlay is built with.
//! - Division, `%` and `>>` would differ for a negative `int`. At every such
//!   site in `garble` the left operand is a non-negative `int` or an
//!   `unsigned int`, except `(~buffer2[..]) & 0xffffffff`, which the C makes
//!   unsigned itself; so unsigned division and shifts are exact here.
//! - A store into a byte truncates (`lo`); a byte argument to `rol8`,
//!   `weird_*` and `rol8x` truncates too (their parameters are `uint8_t`).
//!
//! The differential tests run this and the C on random buffers and compare
//! every byte of all five buffers.

use std::num::Wrapping;

use super::sap_hash::rol8;

type U = Wrapping<u32>;

const fn c(x: u32) -> U {
    Wrapping(x)
}

fn lo(x: U) -> u8 {
    x.0 as u8
}

/// `x % n` as an index.
fn ix(x: U, n: u32) -> usize {
    (x.0 % n) as usize
}

/// `rol8x(unsigned char input, int count)`: not truncated to 8 bits.
fn rol8x(input: u8, count: u32) -> U {
    let i = input as u32;
    Wrapping((i << count) | (i >> (8 - count)))
}

/// `weird_ror8`: 0 for a count of 0, else not truncated.
fn weird_ror8(input: u8, count: U) -> U {
    let n = count.0;
    if n == 0 {
        return c(0);
    }
    let i = input as u32;
    Wrapping(((i >> n) & 0xff) | (i << (8 - n)))
}

/// `weird_rol8`: 0 for a count of 0.
fn weird_rol8(input: u8, count: U) -> U {
    let n = count.0;
    if n == 0 {
        return c(0);
    }
    let i = input as u32;
    Wrapping(((i << n) & 0xff) | (i >> (8 - n)))
}

/// `weird_rol32`: 0 for a count of 0.
fn weird_rol32(input: u8, count: U) -> U {
    let n = count.0;
    if n == 0 {
        return c(0);
    }
    let i = input as u32;
    Wrapping((i << n) ^ (i >> (8 - n)))
}

/// `garble`. Every count passed to the rotations above is `& 7` (or 4) at
/// its call site, so no shift reaches 32.
#[allow(clippy::many_single_char_names)]
pub(crate) fn garble(
    b0: &mut [u8; 20],
    b1: &mut [u8; 210],
    b2: &mut [u8; 35],
    b3: &mut [u8; 132],
    b4: &mut [u8; 21],
) {
    // Byte reads, promoted.
    macro_rules! r0 {
        ($i:expr) => {
            Wrapping(b0[$i] as u32)
        };
    }
    macro_rules! r1 {
        ($i:expr) => {
            Wrapping(b1[$i] as u32)
        };
    }
    macro_rules! r2 {
        ($i:expr) => {
            Wrapping(b2[$i] as u32)
        };
    }
    macro_rules! r3 {
        ($i:expr) => {
            Wrapping(b3[$i] as u32)
        };
    }
    macro_rules! r4 {
        ($i:expr) => {
            Wrapping(b4[$i] as u32)
        };
    }
    // bufferN[bufferM[i] % n]
    macro_rules! at {
        ($r:ident, $x:expr, $n:expr) => {
            $r!(ix($x, $n))
        };
    }

    let (mut a, mut b, mut cc, mut d, mut e): (U, U, U, U, U);
    let (f, g, h, k, m, j): (U, U, U, U, U, U);
    let (r, s, t, u, v, w, x, y, z): (U, U, U, U, U, U, U, U, U);

    b2[12] = lo(c(0x14)
        + (((r1!(64) & c(92)) | ((r1!(99) / c(3)) & c(35)))
            & at!(r4, rol8x(b4[ix(r1!(206), 21)], 4), 21)));

    b1[4] = lo((r1!(99) / c(5)) * (r1!(99) / c(5)) * c(2));
    b2[34] = 0xb8;

    b1[153] = lo(r1!(153) ^ (at!(r2, r1!(203), 35) * at!(r2, r1!(203), 35) * r1!(190)));

    b0[3] = lo(r0!(3) - (((at!(r4, r1!(205), 21) >> 1) & c(80)) | c(0xe6440)));

    b0[16] = 0x93;
    b0[13] = 0x62;

    b1[33] = lo(r1!(33) - (at!(r4, r1!(36), 21) & c(0xf6)));

    let tmp2 = at!(r2, r1!(67), 35);
    b2[12] = 0x07;

    let tmp = at!(r0, r1!(181), 20);
    b1[2] = lo(r1!(2) - c(3136));
    b0[19] = b4[ix(r1!(58), 21)];
    b3[0] = lo(c(92) - at!(r2, r1!(32), 35));

    b3[4] = lo(at!(r2, r1!(15), 35) + c(0x9e));
    b1[34] = lo(r1!(34) + (at!(r4, (at!(r2, r1!(15), 35) + c(0x9e)) & c(0xff), 21) / c(5)));

    b0[19] = lo(r0!(19) + (c(0xfffffee6) - ((at!(r0, r3!(4), 20) >> 1) & c(102))));

    {
        let n = at!(r4, r1!(190), 21);
        let sh1 = (n & c(7)).0 as usize;
        let sh2 = ((c(7) - (n - c(1))) & c(7)).0 as usize;
        b1[15] = lo((c(3)
            * (((r1!(72) >> sh1) ^ (r1!(72) << sh2)) - (c(3) * at!(r4, r1!(126), 21))))
            ^ r1!(15));
    }

    b0[15] = lo(r0!(15) ^ (at!(r2, r1!(181), 35) * at!(r2, r1!(181), 35) * at!(r2, r1!(181), 35)));

    b2[4] = lo(r2!(4) ^ (r1!(202) / c(3)));

    a = c(92) - at!(r0, r3!(0), 20);
    e = (a & c(0xc6)) | (!r1!(105) & c(0xc6)) | (a & !r1!(105));
    b2[1] = lo(r2!(1) + e * e * e);

    b0[19] =
        lo(r0!(19) ^ (((c(224) | (at!(r4, r1!(92), 21) & c(27))) * at!(r2, r1!(41), 35)) / c(3)));

    b1[140] = lo(r1!(140) + weird_ror8(92, r1!(5) & c(7)));

    {
        let p = !r1!(4) ^ at!(r2, r1!(12), 35);
        b2[12] = lo(r2!(12) + (((p | r1!(182)) & c(192)) | (p & r1!(182))));
    }
    b1[36] = lo(r1!(36) + c(125));

    {
        let p = (c(74) & r1!(138)) | ((c(74) | r1!(138)) & r0!(15));
        let q = at!(r0, r1!(43), 20);
        b1[124] = lo(rol8x(lo((p & q) | ((p | q) & c(95))), 4));
    }

    b3[8] = lo(
        (((at!(r0, r3!(4), 20) & c(95)) & ((at!(r4, r1!(68), 21) & c(46)) << 1)) | c(16)) ^ c(92),
    );

    a = r1!(177) + at!(r4, r1!(79), 21);
    d = (((a >> 1) | ((c(3) * r1!(148)) / c(5))) & r2!(1))
        | ((a >> 1) & ((c(3) * r1!(148)) / c(5)));
    b3[12] = lo(c(0) - c(34) - d);

    a = c(8) - (r2!(22) & c(7));
    b = r1!(33) >> ((a & c(7)).0 as usize);
    cc = r1!(33) << ((r2!(22) & c(7)).0 as usize);
    b2[16] = lo(r2!(16)
        + (((at!(r2, r3!(0), 35) & c(159)) | at!(r0, r3!(4), 20) | c(8)) - ((b ^ cc) | c(128))));

    b0[14] = lo(r0!(14) ^ at!(r2, r3!(12), 35));

    a = weird_rol8(
        b4[ix(at!(r0, r1!(201), 20), 21)],
        (at!(r2, r1!(112), 35) << 1) & c(7),
    );
    d = (at!(r0, r1!(208), 20) & c(131)) | (at!(r0, r1!(164), 20) & c(124));
    b1[19] = lo(r1!(19) + ((a & (d / c(5))) | ((a | (d / c(5))) & c(37))));

    {
        let n = at!(r4, r1!(45), 21) + c(92);
        b2[8] = lo(weird_ror8(140, (n * n) & c(7)));
    }

    b1[190] = 56;

    b2[8] = lo(r2!(8) ^ r3!(0));

    b1[53] = lo(!((at!(r0, r1!(83), 20) | c(204)) / c(5)));

    b0[13] = lo(r0!(13) + at!(r0, r1!(41), 20));

    b0[10] =
        lo(((at!(r2, r3!(0), 35) & r1!(2)) | ((at!(r2, r3!(0), 35) | r1!(2)) & r3!(12))) / c(15));

    {
        let p = at!(r4, r1!(2), 21) & c(68);
        let q = at!(r2, r3!(8), 35);
        a = (((c(56) | p) | q) & c(42)) | ((p | c(56)) & q);
    }
    b3[16] = lo(a * a + c(110));

    b3[20] = lo(c(202) - r3!(16));

    b3[24] = b1[151];

    b2[13] = lo(r2!(13) ^ at!(r4, r3!(0), 21));

    b = ((at!(r2, r1!(179), 35) - c(38)) & c(177)) | (r3!(12) & c(177));
    cc = (at!(r2, r1!(179), 35) - c(38)) & r3!(12);
    b3[28] = lo(c(30) + (b | cc) * (b | cc));

    b3[32] = lo(r3!(28) + c(62));

    {
        let p = r3!(20) + (r3!(0) & c(74));
        let q = at!(r4, r3!(0), 21);
        a = (p | !q) & c(121);
        b = p & !q;
    }
    let tmp3 = a | b;
    cc = ((((a | b) ^ c(0xffffffa6)) | r3!(0)) & c(4)) | (((a | b) ^ c(0xffffffa6)) & r3!(0));
    b1[47] = lo((at!(r2, r1!(89), 35) + cc) ^ r1!(47));

    b3[36] = lo(
        ((Wrapping(rol8(lo((tmp & c(179)) + c(68)), 2) as u32) & r0!(3)) | (tmp2 & !r0!(3)))
            - c(15),
    );
    b1[123] = lo(r1!(123) ^ c(221));

    a = (at!(r4, r3!(0), 21) / c(3)) - at!(r2, r3!(4), 35);
    cc = (((r3!(0) & c(163)) + c(92)) & c(246)) | (r3!(0) & c(92));
    e = ((cc | r3!(24)) & c(54)) | (cc & r3!(24));
    b3[40] = lo(a - e);

    b3[44] = lo(tmp3 ^ c(81) ^ (((r3!(0) >> 1) & c(101)) + c(26)));

    b3[48] = lo(at!(r2, r3!(4), 35) & c(27));
    b3[52] = 27;
    b3[56] = 199;

    {
        let p = r3!(40);
        let q = r3!(24);
        let r20 = at!(r4, r3!(0), 20);
        let s21 = at!(r4, r3!(0), 21);
        let inner1 = (((p | q) & c(177)) | (p & q)) & (((r20 & c(177)) | c(176)) | (s21 & !c(3)));
        let inner2 = (((p & q) | ((p | q) & c(177))) & c(199))
            | ((((s21 & c(1)) + c(176)) | (s21 & !c(3))) & r3!(56));
        b3[64] = lo(r3!(4) + (((inner1 | inner2) & !r3!(52)) | r3!(48)));
    }

    b2[33] = lo(r2!(33) ^ r1!(26));

    b1[106] = lo(r1!(106) ^ r3!(20) ^ c(133));
    b2[30] = lo(((r3!(64) / c(3)) - (c(275) | (r3!(0) & c(247)))) ^ at!(r0, r1!(122), 20));

    b1[22] = lo((at!(r2, r1!(90), 35) & c(95)) | c(68));

    a = (at!(r4, r3!(36), 21) & c(184)) | (at!(r2, r3!(44), 35) & !c(184));
    b2[18] = lo(r2!(18) + ((a * a * a) >> 1));

    b2[5] = lo(r2!(5) - at!(r4, r1!(92), 21));

    a = (((r1!(41) & !c(24)) | (at!(r2, r1!(183), 35) & c(24))) & (r3!(16) + c(53)))
        | (r3!(20) & at!(r2, r3!(20), 35));
    b = (r1!(17) & !r3!(44)) | (at!(r0, r1!(59), 20) & r3!(44));
    b2[18] = lo(r2!(18) ^ (a * b));

    a = weird_ror8(b1[11], at!(r2, r1!(28), 35) & c(7)) & c(7);
    b = (((at!(r0, r1!(93), 20) & !r0!(14)) | (r0!(14) & c(150))) & !c(28)) | (r1!(7) & c(28));
    {
        let q = weird_rol8(b2[ix(r3!(0), 35)], a);
        b2[22] = lo((((b | q) & r2!(33)) | (b & q)) + c(74));
    }

    a = r4!(ix(at!(r0, r1!(39), 20) ^ c(217), 21));
    {
        let p = ((r3!(20) | r3!(0)) & c(214)) | (r3!(20) & r3!(0));
        b0[15] = lo(r0!(15) - ((p & a) | ((p | a) & r3!(32))));
    }

    {
        let p = at!(r2, r1!(57), 35);
        let q = at!(r0, r3!(64), 20);
        b = ((p & q) | ((q | p) & c(95)) | (r3!(64) & c(45)) | c(82)) & c(32);
        cc = ((p & q) | ((p | q) & c(95))) & ((r3!(64) & c(45)) | c(82));
    }
    d = ((r3!(0) / c(3)) - (r3!(64) | r1!(22))) ^ (r3!(28) + c(62)) ^ (b | cc);
    t = r0!(ix(d & c(0xff), 20));

    {
        let p = at!(r0, r1!(99), 20);
        b3[68] = lo((p * p * p * p) | at!(r2, r3!(64), 35));
    }

    u = at!(r0, r1!(50), 20);
    w = at!(r2, r1!(138), 35);
    x = at!(r4, r1!(39), 21);
    y = at!(r0, r1!(4), 20);
    z = at!(r4, r1!(202), 21);
    v = at!(r0, r1!(151), 20);
    s = at!(r2, r1!(14), 35);
    r = at!(r0, r1!(145), 20);
    a = (at!(r2, r3!(68), 35) & at!(r0, r1!(209), 20))
        | ((at!(r2, r3!(68), 35) | at!(r0, r1!(209), 20)) & c(24));
    b = weird_rol8(b4[ix(r1!(127), 21)], at!(r2, r3!(68), 35) & c(7));
    cc = (a & r0!(10)) | (b & !r0!(10));
    d = c(7) ^ (r4!(ix(at!(r2, r3!(36), 35), 21)) << 1);
    b3[72] = lo((cc & c(71)) | (d & !c(71)));

    b2[2] = lo(r2!(2)
        + ((((at!(r0, r3!(20), 20) << 1) & c(159)) | (at!(r4, r1!(190), 21) & !c(159)))
            & ((((at!(r4, r3!(64), 21) & c(110)) | (at!(r0, r1!(25), 20) & !c(110))) & !c(150))
                | (r1!(25) & c(150)))));
    b2[14] = lo(r2!(14)
        - (((at!(r2, r3!(20), 35) & (r3!(72) ^ at!(r2, r1!(100), 35))) & !c(34))
            | (r1!(97) & c(34))));

    b0[17] = 115;

    {
        let p = at!(r4, r1!(17), 21);
        let q = at!(r0, r3!(20), 20);
        let xx = ((p | q) & r3!(72)) | (p & q);
        b1[23] =
            lo(r1!(23) ^ (((xx & (r1!(50) / c(3))) | ((xx | (r1!(50) / c(3))) & c(246))) << 1));
    }

    {
        let p = at!(r0, r3!(40), 20);
        b0[13] = lo((((((p | r1!(10)) & c(82)) | (p & r1!(10))) & c(209))
            | ((at!(r0, r1!(39), 20) << 1) & c(46)))
            >> 1);
    }

    b2[33] = lo(r2!(33) - (r1!(113) & c(9)));

    b2[28] = lo(r2!(28) - ((((c(2) | (r1!(110) & c(222))) >> 1) & !c(223)) | (r3!(20) & c(223))));

    j = weird_rol8(lo(v | z), u & c(7));
    a = (r2!(16) & t) | (w & !r2!(16));
    b = (r1!(33) & c(17)) | (x & !c(17));
    e = ((y | ((a + b) / c(5))) & c(147)) | (y & ((a + b) / c(5)));
    {
        let q = r4!(ix((r3!(8) + j + e) & c(0xff), 21));
        m = (r3!(40) & q) | ((r3!(40) | q) & r2!(23));
    }
    {
        let p = at!(r4, r3!(20), 21) - c(48);
        b0[15] = lo(((p & !r1!(184)) | (p & c(189)) | (c(189) & !r1!(184))) & (m * m * m));
    }

    b2[22] = lo(r2!(22) + r1!(183));

    b3[76] = lo((c(3) * at!(r4, r1!(1), 21)) ^ r3!(0));

    a = r2!(ix((r3!(8) + (j + e)) & c(0xff), 35));
    let f1 = (((at!(r4, r1!(178), 21) & a) | ((at!(r4, r1!(178), 21) | a) & c(209)))
        * at!(r0, r1!(13), 20))
        * (at!(r4, r1!(26), 21) >> 1);
    let g1 =
        (f1 + c(0x733ffff9)) * c(198) - (((f1 + c(0x733ffff9)) * c(396) + c(212)) & c(212)) + c(85);
    b3[80] = lo(r3!(36) + (g1 ^ c(148)) + ((g1 ^ c(107)) << 1) - c(127));

    b3[84] = lo((at!(r2, r3!(64), 35) & c(245)) | (at!(r2, r3!(20), 35) & c(10)));

    a = at!(r0, r3!(68), 20) | c(81);
    b2[18] = lo(r2!(18) - (((a * a * a) & !r0!(15)) | ((r3!(80) / c(15)) & r0!(15))));
    {
        let je = r3!(8) + j + e;
        b3[88] = lo(je - at!(r0, r1!(160), 20) + (r4!(ix(r0!(ix(je & c(255), 20)), 21)) / c(3)));
    }

    b = ((r ^ r3!(72)) & !c(198)) | ((s * s) & c(198));
    let f2 = (at!(r4, r1!(69), 21) & r1!(172))
        | ((at!(r4, r1!(69), 21) | r1!(172)) & ((r3!(12) - b) + c(77)));
    b0[16] =
        lo(c(147) - ((r3!(72) & ((f2 & c(251)) | c(1))) | (((f2 & c(250)) | r3!(72)) & c(198))));

    cc = (at!(r4, r1!(168), 21) & at!(r0, r1!(29), 20) & c(7))
        | ((at!(r4, r1!(168), 21) | at!(r0, r1!(29), 20)) & c(6));
    f = (at!(r4, r1!(155), 21) & r1!(105)) | ((at!(r4, r1!(155), 21) | r1!(105)) & c(141));
    b0[3] = lo(r0!(3) - r4!(ix(weird_rol32(lo(f), cc), 21)));

    b1[5] =
        lo(weird_ror8(b0[12], (at!(r0, r1!(61), 20) / c(5)) & c(7))
            ^ (!at!(r2, r3!(84), 35) / c(5)));

    b1[198] = lo(r1!(198) + r1!(3));

    a = c(162) | at!(r2, r3!(64), 35);
    b1[164] = lo(r1!(164) + (a * a) / c(5));

    g = weird_ror8(139, r3!(80) & c(7));
    {
        let p = at!(r4, r3!(64), 21);
        cc = ((p * p * p) & c(95)) | (at!(r0, r3!(40), 20) & !c(95));
    }
    {
        let q = at!(r0, r3!(20), 20);
        b3[92] = lo((g & c(12)) | (q & c(12)) | (g & q) | cc);
    }

    b2[12] = lo(r2!(12) + (((r1!(103) & c(32)) | (r3!(92) & (r1!(103) | c(60))) | c(16)) / c(3)));

    b3[96] = b1[143];

    b3[100] = 27;

    {
        let p = ((r3!(40) & !r2!(8)) | (r1!(35) & r2!(8))) & r3!(64);
        b3[104] = lo(p ^ c(119));
        b3[108] = lo(c(238) & (p << 1));
    }

    b3[112] = lo((!r3!(64) & (r3!(84) / c(3))) ^ c(49));

    b3[116] = lo(c(98) & ((!r3!(64) & (r3!(84) / c(3))) << 1));

    a = (r1!(35) & r2!(8)) | (r3!(40) & !r2!(8));
    b = (a & r3!(64)) | ((r3!(84) / c(3)) & !r3!(64));
    b1[143] = lo(r3!(96)
        - ((b & (c(86) + ((r1!(172) & c(64)) >> 1)))
            | (((((r1!(172) & c(65)) >> 1) ^ c(86))
                | ((!r3!(64) & (r3!(84) / c(3)))
                    | (((r3!(40) & !r2!(8)) | (r1!(35) & r2!(8))) & r3!(64))))
                & r3!(100))));

    b2[29] = 162;

    a = ((at!(r4, r3!(88), 21) & c(160)) | (at!(r0, r1!(125), 20) & c(95))) >> 1;
    b = at!(r2, r1!(149), 35) ^ (r1!(43) * r1!(43));
    b0[15] = lo(r0!(15) + ((b & a) | ((a | b) & c(115))));

    b3[120] = lo(r3!(64) - at!(r0, r3!(40), 20));

    b1[95] = b4[ix(r3!(20), 21)];

    {
        let p = at!(r2, r1!(17), 35);
        a = weird_ror8(b2[ix(r3!(80), 35)], (p * p * p) & c(7));
    }
    b0[7] = lo(r0!(7) - a * a);

    {
        let p = at!(r4, r1!(202), 21);
        b2[8] = lo(r2!(8) - r1!(184) + p * p * p);
    }

    b0[16] = lo((at!(r2, r1!(102), 35) << 1) & c(132));

    b3[124] = lo((at!(r4, r3!(40), 21) >> 1) ^ r3!(68));
    b0[7] = lo(r0!(7)
        - (at!(r0, r1!(191), 20)
            - (((at!(r4, r1!(80), 21) << 1) & !c(177))
                | (r4!(ix(at!(r4, r3!(88), 21), 21)) & c(177)))));

    b0[6] = b0[ix(r1!(119), 20)];

    a = (at!(r4, r1!(190), 21) & !c(209)) | (r1!(118) & c(209));
    b = at!(r0, r3!(120), 20) * at!(r0, r3!(120), 20);
    b0[12] = lo(
        (at!(r0, r3!(84), 20) ^ (at!(r2, r1!(71), 35) + at!(r2, r1!(15), 35)))
            & ((a & b) | ((a | b) & c(27))),
    );

    b = (r1!(32) & at!(r2, r3!(88), 35)) | ((r1!(32) | at!(r2, r3!(88), 35)) & c(23));
    d = ((at!(r4, r1!(57), 21) * c(231)) & c(169)) | (b & c(86));
    let f3 = (((at!(r0, r1!(82), 20) & !c(29)) | (at!(r4, r3!(124), 21) & c(29))) & c(190))
        | (r4!(ix(d / c(5), 21)) & !c(190));
    h = at!(r0, r3!(40), 20) * at!(r0, r3!(40), 20) * at!(r0, r3!(40), 20);
    k = (h & r1!(82)) | (h & c(92)) | (r1!(82) & c(92));
    b3[128] = lo(((f3 & k) | ((f3 | k) & c(192))) ^ (d / c(5)));

    b2[25] = lo(r2!(25)
        ^ (((at!(r0, r3!(120), 20) << 1) * r1!(5))
            - (weird_rol8(b3[76], at!(r4, r3!(124), 21) & c(7)) & (r3!(20) + c(110)))));
}
