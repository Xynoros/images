//! How what a reader hands over is written by the program, and read back.
//!
//! A number is its bytes, the low one first, so every place on a page comes
//! back as the number it was, bit for bit. A text, and a list, is its length
//! and then what is in it.
//!
//! What is read may have been written by a program a document has broken. So
//! nothing here takes a length at its word, and bytes that are no value are
//! `None`.

use crate::question::{Pages, Refused};
use std::io::{Result as Written, Write};
use xynolog_pdf_text::pdf_reader::{
    FormField, Matrix, PdfEncrypted, PdfUnreadable, Pixels, PlacedImage, Run,
};

/// A value that is written by one process and read by another.
pub trait Carried: Sized {
    fn write(&self, to: &mut impl Write) -> Written<()>;

    /// The value at the beginning of `from`, which is then what follows it.
    fn read(from: &mut &[u8]) -> Option<Self>;
}

/// The value that `bytes` are, all of them.
pub fn whole<T: Carried>(mut bytes: &[u8]) -> Option<T> {
    T::read(&mut bytes).filter(|_| bytes.is_empty())
}

macro_rules! number {
    ($($number:ty),*) => {$(
        impl Carried for $number {
            fn write(&self, to: &mut impl Write) -> Written<()> {
                to.write_all(&self.to_le_bytes())
            }

            fn read(from: &mut &[u8]) -> Option<$number> {
                from.split_off(..size_of::<$number>())?
                    .try_into()
                    .ok()
                    .map(<$number>::from_le_bytes)
            }
        }
    )*};
}

number!(u8, u32, u64, f64);

impl Carried for usize {
    fn write(&self, to: &mut impl Write) -> Written<()> {
        (*self as u64).write(to)
    }

    fn read(from: &mut &[u8]) -> Option<usize> {
        u64::read(from)?.try_into().ok()
    }
}

impl Carried for bool {
    fn write(&self, to: &mut impl Write) -> Written<()> {
        u8::from(*self).write(to)
    }

    fn read(from: &mut &[u8]) -> Option<bool> {
        match u8::read(from)? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

impl Carried for String {
    fn write(&self, to: &mut impl Write) -> Written<()> {
        self.len().write(to)?;
        to.write_all(self.as_bytes())
    }

    fn read(from: &mut &[u8]) -> Option<String> {
        let length = usize::read(from)?;
        String::from_utf8(from.split_off(..length)?.to_vec()).ok()
    }
}

impl<T: Carried> Carried for Vec<T> {
    fn write(&self, to: &mut impl Write) -> Written<()> {
        self.len().write(to)?;
        self.iter().try_for_each(|value| value.write(to))
    }

    fn read(from: &mut &[u8]) -> Option<Vec<T>> {
        // Collected through an Option, which makes no room for the length stated: only for what is there.
        (0..usize::read(from)?).map(|_| T::read(from)).collect()
    }
}

impl<T: Carried> Carried for Option<T> {
    fn write(&self, to: &mut impl Write) -> Written<()> {
        self.is_some().write(to)?;
        self.iter().try_for_each(|value| value.write(to))
    }

    fn read(from: &mut &[u8]) -> Option<Option<T>> {
        Some(match bool::read(from)? {
            true => Some(T::read(from)?),
            false => None,
        })
    }
}

impl<T: Carried, E: Carried> Carried for Result<T, E> {
    fn write(&self, to: &mut impl Write) -> Written<()> {
        self.is_ok().write(to)?;
        match self {
            Ok(value) => value.write(to),
            Err(error) => error.write(to),
        }
    }

    fn read(from: &mut &[u8]) -> Option<Result<T, E>> {
        Some(match bool::read(from)? {
            true => Ok(T::read(from)?),
            false => Err(E::read(from)?),
        })
    }
}

/// A structure is its members, one after another. A member that is left out
/// here does not compile.
macro_rules! members {
    ($($name:ident $(<$of:ident>)? { $($member:ident),* })*) => {$(
        impl$(<$of: Carried>)? Carried for $name$(<$of>)? {
            fn write(&self, to: &mut impl Write) -> Written<()> {
                let $name { $($member),* } = self;
                $($member.write(to)?;)*
                Ok(())
            }

            fn read(from: &mut &[u8]) -> Option<Self> {
                $(let $member = Carried::read(from)?;)*
                Some($name { $($member),* })
            }
        }
    )*};
}

members! {
    Matrix { a, b, c, d, e, f }
    Run { text, x, y, width, height, ends_line }
    FormField { name, value, page, x, y, width, height }
    PlacedImage { index, width, height, matrix }
    Pages<T> { count, read }
}

macro_rules! said {
    ($($name:ident),*) => {$(
        impl Carried for $name {
            fn write(&self, to: &mut impl Write) -> Written<()> {
                self.0.write(to)
            }

            fn read(from: &mut &[u8]) -> Option<$name> {
                String::read(from).map($name)
            }
        }
    )*};
}

said!(PdfEncrypted, PdfUnreadable);

impl Carried for Refused {
    fn write(&self, to: &mut impl Write) -> Written<()> {
        match self {
            Refused::Encrypted(why) => {
                false.write(to)?;
                why.write(to)
            }
            Refused::Unreadable(why) => {
                true.write(to)?;
                why.write(to)
            }
        }
    }

    fn read(from: &mut &[u8]) -> Option<Refused> {
        Some(match bool::read(from)? {
            false => Refused::Encrypted(PdfEncrypted::read(from)?),
            true => Refused::Unreadable(PdfUnreadable::read(from)?),
        })
    }
}

impl Carried for Pixels {
    fn write(&self, to: &mut impl Write) -> Written<()> {
        self.width().write(to)?;
        self.height().write(to)?;
        self.rgb().len().write(to)?;
        to.write_all(self.rgb())
    }

    fn read(from: &mut &[u8]) -> Option<Pixels> {
        let (width, height) = (u32::read(from)?, u32::read(from)?);
        let length = usize::read(from)?;
        Pixels::new(width, height, from.split_off(..length)?.to_vec()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Debug;

    fn written(value: &impl Carried) -> Vec<u8> {
        let mut bytes = Vec::new();
        value
            .write(&mut bytes)
            .expect("a Vec takes what it is written");
        bytes
    }

    /// `value` comes back as it was, and nothing comes of a part of it, nor
    /// of it with a byte more.
    fn comes_back<T: Carried + PartialEq + Debug>(value: T) {
        let mut bytes = written(&value);
        assert_eq!(whole(&bytes), Some(value));
        for short in 0..bytes.len() {
            assert_eq!(whole::<T>(&bytes[..short]), None, "{short} bytes");
        }
        bytes.push(0);
        assert_eq!(whole::<T>(&bytes), None);
    }

    fn run(text: &str) -> Run {
        Run {
            text: text.to_owned(),
            x: 72.000_000_000_000_01,
            y: -0.1,
            width: f64::MIN_POSITIVE,
            height: f64::MAX,
            ends_line: true,
        }
    }

    #[test]
    fn whatever_a_reader_hands_over_comes_back_as_it_was() {
        let matrix = Matrix {
            a: 1.0,
            b: 2.0,
            c: 3.0,
            d: 4.0,
            e: 5.0,
            f: 6.0,
        };
        let unreadable = PdfUnreadable("page 2 does not parse".to_owned());
        comes_back(Ok::<_, Refused>(Pages {
            count: 3,
            read: vec![
                Ok(vec![run("Ada"), run("Ωmega 🜁")]),
                Ok(Vec::new()),
                Err(unreadable.clone()),
            ],
        }));
        comes_back(Pages {
            count: 1,
            read: vec![Ok(vec![FormField {
                name: "policy.holderName".to_owned(),
                value: "Ada Lovelace".to_owned(),
                page: 1,
                x: 1.5,
                y: 2.5,
                width: 3.5,
                height: 4.5,
            }])],
        });
        comes_back(Ok::<_, PdfUnreadable>(vec![PlacedImage {
            index: 7,
            width: 8000,
            height: 6000,
            matrix,
        }]));
        let pixels = Pixels::new(1, 2, vec![1, 2, 3, 4, 5, 6]).expect("two pixels");
        comes_back(Ok::<_, PdfUnreadable>(Some(pixels)));
        comes_back(Ok::<Option<Pixels>, PdfUnreadable>(None));
        comes_back(Err::<Option<Pixels>, _>(unreadable.clone()));
        comes_back(Err::<String, _>(Refused::Unreadable(unreadable)));
        comes_back(Err::<String, _>(Refused::Encrypted(PdfEncrypted(
            "a password is asked for".to_owned(),
        ))));
    }

    #[test]
    fn a_number_comes_back_bit_for_bit_where_it_is_none_a_page_has_too() {
        for number in [
            0.1 + 0.2,
            -0.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::from_bits(1),
        ] {
            let read: f64 = whole(&written(&number)).expect("a number is read");
            assert_eq!(read.to_bits(), number.to_bits());
        }
    }

    #[test]
    fn a_length_that_is_not_what_follows_it_is_no_value_and_takes_no_memory() {
        for length in [1, u64::from(u32::MAX), u64::MAX] {
            let bytes = written(&length);
            assert_eq!(whole::<String>(&bytes), None);
            assert_eq!(whole::<Vec<Run>>(&bytes), None);
            let sized = [written(&1_u32), written(&1_u32), bytes].concat();
            assert_eq!(whole::<Pixels>(&sized), None);
        }
    }

    #[test]
    fn bytes_that_are_no_value_are_none() {
        assert_eq!(whole::<bool>(&[2]), None);
        assert_eq!(
            whole::<String>(&[written(&1_u64), vec![0xFF]].concat()),
            None
        );
        // Three bytes for one pixel, and six were promised by its size.
        let short = [written(&1_u32), written(&2_u32), written(&vec![0_u8; 3])].concat();
        assert_eq!(whole::<Pixels>(&short), None);
    }
}
