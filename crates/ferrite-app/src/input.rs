//! 中文文本的光标与增删（Orjux，Dec 11 2026）。
//!
//! 原来的光标（`tail`）数的是**字节**：一个汉字占 3 字节，按一下 ◀ 落进字中间，删除删掉半个字，
//! 提交又把半个字接回末尾——所以所有能打中文的页面都会出现"删一下跳两个字"、半个字变方块、
//! 提交后尾巴上是乱码。这里把这件事收到一处：光标数的是**字**，切、删、插都只落在字的边界上，
//! 装不下就整字不收（绝不截半个）。信道名/区域名、APRS 发信/留言/自动回复都走这里。

/// 一段文本有几个字（汉字一个、ASCII 一个；只看 UTF-8 头字节，不分配）。
pub fn count(b: &[u8]) -> usize {
    b.iter().filter(|&&c| c & 0xC0 != 0x80).count()
}

/// 从末尾往前数 `n` 个字后的字节位置（光标处）；`n` 超过字数就到 0。
pub fn cut(b: &[u8], n: usize) -> usize {
    let mut i = b.len();
    for _ in 0..n {
        if i == 0 {
            return 0;
        }
        i -= 1;
        while i > 0 && b[i] & 0xC0 == 0x80 {
            i -= 1;
        }
    }
    i
}

/// 最后一个字的起点（空文本为 0）：删一个字就是把缓冲截到这里。
pub fn last(b: &[u8]) -> usize {
    cut(b, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_characters_not_bytes() {
        assert_eq!(count(b""), 0);
        assert_eq!(count(b"abc"), 3);
        assert_eq!(count("你好".as_bytes()), 2);
        assert_eq!(count("a你b好".as_bytes()), 4);
    }

    #[test]
    fn cut_lands_on_boundaries() {
        let t = "a你好".as_bytes(); // 1 + 3 + 3
        assert_eq!(cut(t, 0), t.len());
        assert_eq!(cut(t, 1), 4); // before 好
        assert_eq!(cut(t, 2), 1); // before 你
        assert_eq!(cut(t, 3), 0);
        assert_eq!(cut(t, 9), 0, "past the start is the start");
        for n in 0..=count(t) {
            let k = cut(t, n);
            assert!(core::str::from_utf8(&t[..k]).is_ok(), "prefix at {} is whole text", k);
            assert!(core::str::from_utf8(&t[k..]).is_ok(), "suffix at {} is whole text", k);
        }
    }

    #[test]
    fn last_starts_the_last_character() {
        assert_eq!(last(b""), 0);
        assert_eq!(last(b"abc"), 2);
        assert_eq!(last("你".as_bytes()), 0);
        assert_eq!(last("a你".as_bytes()), 1);
    }
}
