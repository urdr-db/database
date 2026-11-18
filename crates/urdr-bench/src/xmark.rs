//! A seeded generator for XMark-shaped auction documents.
//!
//! It follows the XMark schema (Schmidt et al., "XMark: A Benchmark for XML
//! Data Management", VLDB 2002): a `site` with items in six regions,
//! categories, a category graph, people, open and closed auctions, all
//! scaled linearly by a scale factor. Element counts per scale factor
//! match the original `xmlgen`, and document sizes are close to it
//! (about 1.1 MB at 0.01 and 110 MB at 1.0), but the text and the exact
//! bytes differ, so numbers are comparable across Urdr versions, not with
//! published XMark results.
//!
//! The output is a pure function of the scale factor and the seed.

// Markup is written line by line; `write!` with a trailing newline reads best.
#![allow(clippy::write_with_newline)]

use std::io::{self, Write};

/// Element counts at scale factor 1.0, as in `xmlgen`.
const REGIONS: [(&str, u64); 6] = [
    ("africa", 550),
    ("asia", 2_000),
    ("australia", 2_200),
    ("europe", 6_000),
    ("namerica", 10_000),
    ("samerica", 1_000),
];
const CATEGORIES: u64 = 1_000;
const PEOPLE: u64 = 25_500;
const OPEN_AUCTIONS: u64 = 12_000;
const CLOSED_AUCTIONS: u64 = 9_750;

/// Default seed, so that documents are identical everywhere.
pub const DEFAULT_SEED: u64 = 0x5852_4D41_524B; // "XMARK"

const WORDS: &[&str] = &[
    "abandon",
    "ability",
    "absent",
    "accept",
    "account",
    "across",
    "action",
    "admire",
    "advice",
    "afford",
    "afraid",
    "against",
    "agree",
    "ahead",
    "allow",
    "almost",
    "alone",
    "already",
    "amount",
    "ancient",
    "angel",
    "anger",
    "answer",
    "anxious",
    "appear",
    "argue",
    "arrive",
    "attend",
    "autumn",
    "avoid",
    "awake",
    "balance",
    "banish",
    "battle",
    "beauty",
    "become",
    "before",
    "behold",
    "belief",
    "beneath",
    "betray",
    "beyond",
    "bitter",
    "blood",
    "border",
    "borrow",
    "bounty",
    "brave",
    "breath",
    "bright",
    "brother",
    "burden",
    "candle",
    "castle",
    "cause",
    "censure",
    "certain",
    "change",
    "charity",
    "cheer",
    "child",
    "choose",
    "circle",
    "citizen",
    "clamour",
    "climate",
    "comfort",
    "command",
    "common",
    "conceal",
    "confess",
    "consent",
    "constant",
    "content",
    "council",
    "country",
    "courage",
    "course",
    "cousin",
    "crown",
    "cruel",
    "custom",
    "danger",
    "daughter",
    "debate",
    "deceive",
    "decree",
    "deliver",
    "depart",
    "deserve",
    "desire",
    "despair",
    "devise",
    "dignity",
    "discord",
    "distant",
    "divine",
    "doubt",
    "dream",
    "duty",
    "eager",
    "earth",
    "embrace",
    "empire",
    "enemy",
    "engage",
    "envy",
    "error",
    "escape",
    "estate",
    "evening",
    "excuse",
    "exile",
    "faith",
    "falcon",
    "famine",
    "father",
    "favour",
    "feast",
    "fellow",
    "fierce",
    "flatter",
    "follow",
    "folly",
    "forest",
    "fortune",
    "freedom",
    "friend",
    "garden",
    "gentle",
    "glory",
    "govern",
    "grace",
    "grief",
    "guard",
    "guilty",
    "happy",
    "harbour",
    "harvest",
    "heaven",
    "honest",
    "honour",
    "humble",
    "idle",
    "image",
    "injury",
    "island",
    "jealous",
    "journey",
    "judge",
    "justice",
    "kingdom",
    "kinsman",
    "labour",
    "language",
    "laughter",
    "leisure",
    "letter",
    "liberty",
    "lightning",
    "loyal",
    "madness",
    "majesty",
    "malice",
    "manner",
    "market",
    "master",
    "meadow",
    "measure",
    "mercy",
    "merit",
    "message",
    "mighty",
    "mirror",
    "mischief",
    "modest",
    "moment",
    "morning",
    "mother",
    "motion",
    "murder",
    "music",
    "nature",
    "neighbour",
    "noble",
    "notice",
    "number",
    "obey",
    "office",
    "opinion",
    "orchard",
    "patience",
    "peace",
    "people",
    "perfect",
    "person",
    "pilgrim",
    "pity",
    "pleasure",
    "poison",
    "prayer",
    "presence",
    "pride",
    "prince",
    "prison",
    "promise",
    "proud",
    "purpose",
    "quarrel",
    "queen",
    "question",
    "quiet",
    "reason",
    "rebel",
    "remedy",
    "report",
    "respect",
    "revenge",
    "river",
    "rumour",
    "sacred",
    "season",
    "secret",
    "servant",
    "shadow",
    "silence",
    "silver",
    "sister",
    "slander",
    "soldier",
    "sorrow",
    "spirit",
    "station",
    "storm",
    "stranger",
    "subject",
    "summer",
    "sword",
    "tempest",
    "temple",
    "thunder",
    "tongue",
    "treason",
    "trouble",
    "truth",
    "tyrant",
    "valour",
    "vanity",
    "venture",
    "virtue",
    "voyage",
    "wander",
    "warrant",
    "weather",
    "widow",
    "winter",
    "wisdom",
    "witness",
    "wonder",
    "worthy",
    "youth",
    "zeal",
];

const FIRST: &[&str] = &[
    "Aino", "Bjorn", "Carla", "Dmitri", "Elif", "Farah", "Goran", "Hana", "Ines", "Jonas", "Kaori",
    "Lukas", "Maren", "Nils", "Olga", "Petra", "Quinn", "Rosa", "Sven", "Tarja", "Uma", "Vera",
    "Wiebke", "Xenia", "Yusuf", "Zora",
];
const LAST: &[&str] = &[
    "Adler",
    "Berg",
    "Castro",
    "Dvorak",
    "Eklund",
    "Fischer",
    "Garcia",
    "Horak",
    "Ito",
    "Jensen",
    "Kowalski",
    "Lindqvist",
    "Moreau",
    "Novak",
    "Okafor",
    "Pereira",
    "Quist",
    "Rossi",
    "Svoboda",
    "Tanaka",
    "Ueda",
    "Varga",
    "Weber",
    "Yilmaz",
    "Zeman",
];
const COUNTRIES: &[&str] = &[
    "United States",
    "Czech Republic",
    "Germany",
    "Japan",
    "Brazil",
    "Kenya",
    "Australia",
    "Canada",
    "France",
    "India",
];
const CITIES: &[&str] = &[
    "Prague", "Brno", "Lyon", "Osaka", "Recife", "Nairobi", "Perth", "Quebec", "Pune", "Denver",
];
const EDUCATION: &[&str] = &["High School", "College", "Graduate School", "Other"];
const PAYMENT: &[&str] = &["Creditcard", "Money order", "Personal Check", "Cash"];
const SHIPPING: &[&str] = &[
    "Will ship only within country",
    "Will ship internationally",
    "Buyer pays fixed shipping charges",
    "See description for charges",
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            ((u128::from(self.next()) * u128::from(n)) >> 64) as u64
        }
    }

    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len() as u64) as usize]
    }
}

fn scaled(base: u64, scale: f64) -> u64 {
    ((base as f64 * scale).round() as u64).max(1)
}

/// Element counts for one document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    /// Items across all regions.
    pub items: u64,
    /// Categories.
    pub categories: u64,
    /// People.
    pub people: u64,
    /// Open auctions.
    pub open_auctions: u64,
    /// Closed auctions.
    pub closed_auctions: u64,
}

/// The element counts used at `scale`.
#[must_use]
pub fn counts(scale: f64) -> Counts {
    Counts {
        items: REGIONS.iter().map(|(_, n)| scaled(*n, scale)).sum(),
        categories: scaled(CATEGORIES, scale),
        people: scaled(PEOPLE, scale),
        open_auctions: scaled(OPEN_AUCTIONS, scale),
        closed_auctions: scaled(CLOSED_AUCTIONS, scale),
    }
}

struct Gen<W: Write> {
    out: W,
    rng: Rng,
    c: Counts,
}

impl<W: Write> Gen<W> {
    fn words(&mut self, n: u64) -> io::Result<()> {
        for i in 0..n {
            if i > 0 {
                self.out.write_all(b" ")?;
            }
            let w = self.rng.pick(WORDS);
            self.out.write_all(w.as_bytes())?;
        }
        Ok(())
    }

    /// Mixed content with occasional `bold`, `keyword` and `emph` markup.
    fn text(&mut self, min: u64, max: u64) -> io::Result<()> {
        self.out.write_all(b"<text>")?;
        let n = self.rng.range(min, max);
        let mut i = 0;
        while i < n {
            let run = self.rng.range(3, 12).min(n - i);
            if self.rng.chance(20) {
                let tag = self.rng.pick(&["bold", "keyword", "emph"]);
                write!(self.out, " <{tag}>")?;
                self.words(run)?;
                write!(self.out, "</{tag}> ")?;
            } else {
                self.words(run)?;
                self.out.write_all(b" ")?;
            }
            i += run;
        }
        self.out.write_all(b"</text>\n")
    }

    fn description(&mut self) -> io::Result<()> {
        self.out.write_all(b"<description>")?;
        if self.rng.chance(70) {
            self.text(35, 200)?;
        } else {
            self.out.write_all(b"<parlist>")?;
            for _ in 0..self.rng.range(2, 4) {
                self.out.write_all(b"<listitem>")?;
                self.text(18, 90)?;
                self.out.write_all(b"</listitem>")?;
            }
            self.out.write_all(b"</parlist>")?;
        }
        self.out.write_all(b"</description>\n")
    }

    fn annotation(&mut self) -> io::Result<()> {
        let author = self.rng.below(self.c.people);
        write!(self.out, "<annotation><author person=\"person{author}\"/>")?;
        self.description()?;
        write!(
            self.out,
            "<happiness>{}</happiness></annotation>\n",
            self.rng.range(1, 10)
        )
    }

    fn date(&mut self) -> io::Result<()> {
        write!(
            self.out,
            "{:02}/{:02}/{}",
            self.rng.range(1, 12),
            self.rng.range(1, 28),
            self.rng.range(1998, 2001)
        )
    }

    fn name(&mut self) -> io::Result<()> {
        let (f, l) = (self.rng.pick(FIRST), self.rng.pick(LAST));
        write!(self.out, "{f} {l}")
    }

    fn item(&mut self, id: u64) -> io::Result<()> {
        let featured = if self.rng.chance(10) {
            " featured=\"yes\""
        } else {
            ""
        };
        write!(self.out, "<item id=\"item{id}\"{featured}>\n<location>")?;
        let country = self.rng.pick(COUNTRIES);
        write!(
            self.out,
            "{country}</location>\n<quantity>{}</quantity>\n<name>",
            self.rng.range(1, 2)
        )?;
        let n = self.rng.range(1, 4);
        self.words(n)?;
        let pay = self.rng.pick(PAYMENT);
        write!(self.out, "</name>\n<payment>{pay}</payment>\n")?;
        self.description()?;
        let ship = self.rng.pick(SHIPPING);
        write!(self.out, "<shipping>{ship}</shipping>\n")?;
        for _ in 0..self.rng.range(1, 5) {
            let cat = self.rng.below(self.c.categories);
            write!(self.out, "<incategory category=\"category{cat}\"/>\n")?;
        }
        self.out.write_all(b"<mailbox>\n")?;
        for _ in 0..self.rng.below(4) {
            self.out.write_all(b"<mail><from>")?;
            self.name()?;
            self.out.write_all(b"</from><to>")?;
            self.name()?;
            self.out.write_all(b"</to><date>")?;
            self.date()?;
            self.out.write_all(b"</date>")?;
            self.text(20, 140)?;
            self.out.write_all(b"</mail>\n")?;
        }
        self.out.write_all(b"</mailbox>\n</item>\n")
    }

    fn person(&mut self, id: u64) -> io::Result<()> {
        write!(self.out, "<person id=\"person{id}\">\n<name>")?;
        self.name()?;
        let (f, l) = (
            self.rng.pick(LAST).to_ascii_lowercase(),
            self.rng.below(1000),
        );
        write!(
            self.out,
            "</name>\n<emailaddress>mailto:{f}{l}@example.org</emailaddress>\n"
        )?;
        if self.rng.chance(50) {
            write!(
                self.out,
                "<phone>+{} ({}) {}</phone>\n",
                self.rng.range(1, 99),
                self.rng.range(10, 999),
                self.rng.range(1_000_000, 99_999_999)
            )?;
        }
        if self.rng.chance(50) {
            let (city, country) = (self.rng.pick(CITIES), self.rng.pick(COUNTRIES));
            write!(
                self.out,
                "<address>\n<street>{} {} St</street>\n<city>{city}</city>\n<country>{country}</country>\n<zipcode>{}</zipcode>\n</address>\n",
                self.rng.range(1, 99),
                self.rng.pick(WORDS),
                self.rng.range(10, 99_999)
            )?;
        }
        if self.rng.chance(50) {
            write!(
                self.out,
                "<homepage>http://www.example.org/~{l}</homepage>\n"
            )?;
        }
        if self.rng.chance(50) {
            write!(
                self.out,
                "<creditcard>{} {} {} {}</creditcard>\n",
                self.rng.range(1000, 9999),
                self.rng.range(1000, 9999),
                self.rng.range(1000, 9999),
                self.rng.range(1000, 9999)
            )?;
        }
        if self.rng.chance(50) {
            write!(
                self.out,
                "<profile income=\"{}.{:02}\">\n",
                self.rng.range(9_000, 100_000),
                self.rng.below(100)
            )?;
            for _ in 0..self.rng.below(5) {
                let cat = self.rng.below(self.c.categories);
                write!(self.out, "<interest category=\"category{cat}\"/>\n")?;
            }
            if self.rng.chance(50) {
                let e = self.rng.pick(EDUCATION);
                write!(self.out, "<education>{e}</education>\n")?;
            }
            if self.rng.chance(50) {
                let g = self.rng.pick(&["male", "female"]);
                write!(self.out, "<gender>{g}</gender>\n")?;
            }
            let b = self.rng.pick(&["Yes", "No"]);
            write!(self.out, "<business>{b}</business>\n")?;
            if self.rng.chance(50) {
                write!(self.out, "<age>{}</age>\n", self.rng.range(18, 60))?;
            }
            self.out.write_all(b"</profile>\n")?;
        }
        self.out.write_all(b"<watches>\n")?;
        for _ in 0..self.rng.below(5) {
            let a = self.rng.below(self.c.open_auctions);
            write!(self.out, "<watch open_auction=\"open_auction{a}\"/>\n")?;
        }
        self.out.write_all(b"</watches>\n</person>\n")
    }

    fn open_auction(&mut self, id: u64) -> io::Result<()> {
        let initial = self.rng.range(1, 300);
        write!(
            self.out,
            "<open_auction id=\"open_auction{id}\">\n<initial>{initial}.{:02}</initial>\n",
            self.rng.below(100)
        )?;
        if self.rng.chance(50) {
            write!(
                self.out,
                "<reserve>{}.{:02}</reserve>\n",
                initial + self.rng.range(1, 300),
                self.rng.below(100)
            )?;
        }
        let mut current = initial;
        for _ in 0..self.rng.below(12) {
            let inc = self.rng.range(1, 30);
            current += inc;
            self.out.write_all(b"<bidder>\n<date>")?;
            self.date()?;
            let p = self.rng.below(self.c.people);
            write!(
                self.out,
                "</date>\n<time>{:02}:{:02}:{:02}</time>\n<personref person=\"person{p}\"/>\n<increase>{inc}.00</increase>\n</bidder>\n",
                self.rng.below(24),
                self.rng.below(60),
                self.rng.below(60)
            )?;
        }
        write!(self.out, "<current>{current}.00</current>\n")?;
        if self.rng.chance(30) {
            self.out.write_all(b"<privacy>Yes</privacy>\n")?;
        }
        let (item, seller) = (self.rng.below(self.c.items), self.rng.below(self.c.people));
        write!(
            self.out,
            "<itemref item=\"item{item}\"/>\n<seller person=\"person{seller}\"/>\n"
        )?;
        self.annotation()?;
        let kind = self.rng.pick(&["Regular", "Featured"]);
        write!(
            self.out,
            "<quantity>{}</quantity>\n<type>{kind}</type>\n<interval><start>",
            self.rng.range(1, 2)
        )?;
        self.date()?;
        self.out.write_all(b"</start><end>")?;
        self.date()?;
        self.out.write_all(b"</end></interval>\n</open_auction>\n")
    }

    fn closed_auction(&mut self) -> io::Result<()> {
        let (seller, buyer, item) = (
            self.rng.below(self.c.people),
            self.rng.below(self.c.people),
            self.rng.below(self.c.items),
        );
        write!(
            self.out,
            "<closed_auction>\n<seller person=\"person{seller}\"/>\n<buyer person=\"person{buyer}\"/>\n<itemref item=\"item{item}\"/>\n<price>{}.{:02}</price>\n<date>",
            self.rng.range(1, 500),
            self.rng.below(100)
        )?;
        self.date()?;
        let kind = self.rng.pick(&["Regular", "Featured"]);
        write!(
            self.out,
            "</date>\n<quantity>{}</quantity>\n<type>{kind}</type>\n",
            self.rng.range(1, 2)
        )?;
        self.annotation()?;
        self.out.write_all(b"</closed_auction>\n")
    }

    fn site(&mut self, scale: f64) -> io::Result<()> {
        self.out
            .write_all(b"<?xml version=\"1.0\" standalone=\"yes\"?>\n<site>\n<regions>\n")?;
        let mut id = 0;
        for (region, base) in REGIONS {
            write!(self.out, "<{region}>\n")?;
            for _ in 0..scaled(base, scale) {
                self.item(id)?;
                id += 1;
            }
            write!(self.out, "</{region}>\n")?;
        }
        self.out.write_all(b"</regions>\n<categories>\n")?;
        for i in 0..self.c.categories {
            write!(self.out, "<category id=\"category{i}\">\n<name>")?;
            let n = self.rng.range(1, 3);
            self.words(n)?;
            self.out.write_all(b"</name>\n")?;
            self.description()?;
            self.out.write_all(b"</category>\n")?;
        }
        self.out.write_all(b"</categories>\n<catgraph>\n")?;
        for _ in 0..self.c.categories {
            let (f, t) = (
                self.rng.below(self.c.categories),
                self.rng.below(self.c.categories),
            );
            write!(
                self.out,
                "<edge from=\"category{f}\" to=\"category{t}\"/>\n"
            )?;
        }
        self.out.write_all(b"</catgraph>\n<people>\n")?;
        for i in 0..self.c.people {
            self.person(i)?;
        }
        self.out.write_all(b"</people>\n<open_auctions>\n")?;
        for i in 0..self.c.open_auctions {
            self.open_auction(i)?;
        }
        self.out
            .write_all(b"</open_auctions>\n<closed_auctions>\n")?;
        for _ in 0..self.c.closed_auctions {
            self.closed_auction()?;
        }
        self.out.write_all(b"</closed_auctions>\n</site>\n")?;
        self.out.flush()
    }
}

/// Writes an XMark-shaped document at `scale` (for example 0.01 to 1.0)
/// to `out`. The same `scale` and `seed` always give the same bytes.
///
/// # Errors
/// Errors from `out`.
pub fn generate<W: Write>(scale: f64, seed: u64, out: W) -> io::Result<()> {
    let mut g = Gen {
        out,
        rng: Rng(seed ^ scale.to_bits()),
        c: counts(scale),
    };
    g.site(scale)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    fn doc(scale: f64, seed: u64) -> Vec<u8> {
        let mut v = Vec::new();
        generate(scale, seed, &mut v).unwrap();
        v
    }

    #[test]
    fn deterministic() {
        assert_eq!(doc(0.001, 1), doc(0.001, 1));
        assert_ne!(doc(0.001, 1), doc(0.001, 2));
    }

    #[test]
    fn well_formed_with_expected_counts() {
        let d = doc(0.01, DEFAULT_SEED);
        let mut reader = quick_xml::Reader::from_reader(d.as_slice());
        let mut buf = Vec::new();
        let (mut items, mut people, mut open, mut closed, mut depth) = (0, 0, 0, 0, 0i64);
        loop {
            match reader.read_event_into(&mut buf).unwrap() {
                quick_xml::events::Event::Start(e) => {
                    depth += 1;
                    match e.name().as_ref() {
                        b"item" => items += 1,
                        b"person" => people += 1,
                        b"open_auction" => open += 1,
                        b"closed_auction" => closed += 1,
                        _ => {}
                    }
                }
                quick_xml::events::Event::End(_) => depth -= 1,
                quick_xml::events::Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        assert_eq!(depth, 0);
        let c = counts(0.01);
        assert_eq!(
            (items, people, open, closed),
            (c.items, c.people, c.open_auctions, c.closed_auctions)
        );
        // xmlgen produces about 1.1 MB at 0.01; stay in the same ballpark.
        let mb = d.len() as f64 / 1e6;
        assert!((0.7..1.6).contains(&mb), "size {mb} MB");
    }
}
