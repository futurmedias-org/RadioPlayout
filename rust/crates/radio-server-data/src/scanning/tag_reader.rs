//! Lecture des tags ID3 / Vorbis / MP4 / ASF / RIFF. Repli sur le nom de fichier.
//!
//! Le C# passe par TagLibSharp ; ici `lofty` lit les conteneurs, et ce module en tire les memes champs que TagLibSharp, y compris ceux qu'il laisse vides
//! (editeur et ISRC d'un Ogg) : une mediatheque scannee par l'un ou l'autre serveur donne les memes fiches.

use std::fs::File;
use std::io::{BufReader, Seek};
use std::path::Path;

use lofty::aac::AacFile;
use lofty::ape::ApeTag;
use lofty::config::{ParseOptions, ParsingMode};
use lofty::file::AudioFile;
use lofty::flac::FlacFile;
use lofty::id3::v1::{GENRES, Id3v1Tag};
use lofty::id3::v2::{Frame, FrameId, Id3v2Tag, Id3v2Version};
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::{RiffInfoList, WavFile, WavFormat};
use lofty::mp4::{AtomData, AtomIdent, Ilst, Mp4Codec, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OpusFile, VorbisFile};
use radio_contracts::text;

use super::tag_formats::{asf, join, mp4_duration_ms, mpeg, split_list, wave_format};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FileTags {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub publisher: Option<String>,
    /// Toujours absent : l'auteur des paroles se renseigne a la main ou par import.
    pub author: Option<String>,
    pub composer: Option<String>,
    pub isrc: Option<String>,
    pub bpm: Option<i32>,
    pub musical_key: Option<String>,
    pub comment: Option<String>,
    pub duration_ms: i32,
    pub sample_rate: Option<i32>,
    pub channels: Option<i32>,
    pub bitrate_kbps: Option<i32>,
    pub codec: Option<String>,
}

/// Champs d'un tag, listes deja jointes par « ; ».
#[derive(Debug, Default)]
pub(super) struct Fields {
    pub title: Option<String>,
    pub performers: Option<String>,
    pub album: Option<String>,
    pub album_artists: Option<String>,
    pub year: u32,
    pub genres: Option<String>,
    pub publisher: Option<String>,
    pub composers: Option<String>,
    pub isrc: Option<String>,
    pub bpm: u32,
    pub key: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct Format {
    pub duration_ms: i32,
    pub sample_rate: Option<i32>,
    pub channels: Option<i32>,
    pub bitrate_kbps: Option<i32>,
    pub codec: Option<String>,
}

/// Lit les tags d'un fichier. Un fichier illisible (exotique, corrompu) rend son nom : le scan continue, et l'analyse FFmpeg fournira la duree.
pub fn read(path: &str) -> FileTags {
    let path = Path::new(path);
    let mut title = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let mut artist = String::new();
    if let Some((before, after)) = title.split_once(" - ").filter(|(before, _)| !before.is_empty()) {
        (artist, title) = (before.trim().to_owned(), after.trim().to_owned());
    }
    // Une bibliotheque tierce qui panique sur un fichier tordu ne doit pas emporter le scan.
    let opened = std::panic::catch_unwind(|| open(path)).unwrap_or_else(|_| Err("lecture interrompue".into()));
    let (f, p) = match opened {
        Ok(read) => read,
        Err(error) => {
            tracing::debug!("Tags illisibles : {} : {error}", path.display());
            return FileTags {
                title,
                artist,
                ..Default::default()
            };
        }
    };
    FileTags {
        title: clean(f.title).unwrap_or(title),
        artist: clean(f.performers).unwrap_or(artist),
        album: clean(f.album),
        album_artist: clean(f.album_artists),
        year: Some(f.year as i32).filter(|y| (1..3000).contains(y)),
        genre: clean(f.genres),
        publisher: clean(f.publisher),
        author: None,
        composer: clean(f.composers),
        isrc: clean(f.isrc).map(|i| text::upper(&i.replace('-', ""))),
        bpm: Some(f.bpm as i32).filter(|b| (1..400).contains(b)),
        musical_key: clean(f.key),
        comment: clean(f.comment),
        duration_ms: p.duration_ms,
        sample_rate: p.sample_rate.filter(|v| *v > 0),
        channels: p.channels.filter(|v| *v > 0),
        bitrate_kbps: p.bitrate_kbps.filter(|v| *v > 0),
        codec: p.codec,
    }
}

fn clean(value: Option<String>) -> Option<String> {
    let value = value?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| text::truncate(&trimmed.replace('\0', " "), 256).to_owned())
}

// ------------------------------------------------------------------ conteneurs

type Opened = Result<(Fields, Format), Box<dyn std::error::Error + Send + Sync>>;

fn options() -> ParseOptions {
    ParseOptions::new()
        .parsing_mode(ParsingMode::Relaxed)
        .read_cover_art(false)
        .implicit_conversions(false)
}

/// Le lecteur se choisit a l'extension, comme TagLibSharp.
fn open(path: &Path) -> Opened {
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let mut file = File::open(path)?;
    if extension == "wma" {
        return Ok(asf(&mut file)?);
    }
    if extension == "mp3" {
        let format = mpeg(&mut file)?;
        file.rewind()?;
        let tags = MpegFile::read_from(&mut BufReader::new(file), options().read_properties(false))?;
        return Ok((
            merge([tags.id3v2().map(id3v2), tags.ape().map(ape), tags.id3v1().map(id3v1)]),
            format,
        ));
    }
    let mut reader = BufReader::new(file);
    match extension.as_str() {
        "aac" => {
            let file = AacFile::read_from(&mut reader, options())?;
            let p = file.properties();
            let format = Format {
                duration_ms: ms(p.duration()),
                sample_rate: Some(p.sample_rate() as i32),
                channels: Some(p.channels().into()),
                bitrate_kbps: Some(p.audio_bitrate() as i32),
                codec: Some("ADTS AAC".into()),
            };
            Ok((merge([file.id3v2().map(id3v2), file.id3v1().map(id3v1)]), format))
        }
        "flac" => {
            let file = FlacFile::read_from(&mut reader, options())?;
            let p = file.properties();
            let format = Format {
                duration_ms: ms(p.duration()),
                sample_rate: Some(p.sample_rate() as i32),
                channels: Some(p.channels().into()),
                bitrate_kbps: Some(p.audio_bitrate() as i32),
                codec: Some("Flac Audio".into()),
            };
            Ok((
                merge([file.vorbis_comments().map(|t| vorbis(t, true)), file.id3v2().map(id3v2)]),
                format,
            ))
        }
        "ogg" | "oga" => {
            let file = VorbisFile::read_from(&mut reader, options())?;
            let p = file.properties();
            let format = Format {
                duration_ms: ms(p.duration()),
                sample_rate: Some(p.sample_rate() as i32),
                channels: Some(p.channels().into()),
                bitrate_kbps: Some((f64::from(p.bitrate_nominal()) / 1000.0).round_ties_even() as i32),
                codec: Some(format!("Vorbis Version {} Audio", p.version())),
            };
            Ok((vorbis(file.vorbis_comments(), false), format))
        }
        "opus" => {
            let file = OpusFile::read_from(&mut reader, options())?;
            let p = file.properties();
            let format = Format {
                duration_ms: ms(p.duration()),
                sample_rate: Some(48_000),
                channels: Some(p.channels().into()),
                bitrate_kbps: None,
                codec: Some(format!("Opus Version {} Audio", p.version())),
            };
            Ok((vorbis(file.vorbis_comments(), false), format))
        }
        "m4a" | "mp4" => {
            let duration = mp4_duration_ms(reader.get_mut())?;
            reader.rewind()?;
            let file = Mp4File::read_from(&mut reader, options())?;
            let p = file.properties();
            let (codec, bitrate) = match p.codec() {
                Some(Mp4Codec::ALAC) => ("alac", None),
                Some(Mp4Codec::FLAC) => ("fLaC", None),
                _ => ("mp4a", p.audio_bitrate()),
            };
            let format = Format {
                duration_ms: duration.unwrap_or_else(|| ms(p.duration())),
                sample_rate: p.sample_rate().map(|v| v as i32),
                channels: p.channels().map(Into::into),
                bitrate_kbps: bitrate.map(|v| v as i32),
                codec: Some(format!("MPEG-4 Audio ({codec})")),
            };
            Ok((file.ilst().map(mp4).unwrap_or_default(), format))
        }
        "wav" => {
            let file = WavFile::read_from(&mut reader, options())?;
            let p = file.properties();
            let format = Format {
                duration_ms: ms(p.duration()),
                sample_rate: Some(p.sample_rate() as i32),
                channels: Some(p.channels().into()),
                bitrate_kbps: Some(p.bitrate() as i32),
                codec: Some(match p.format() {
                    // Un format « etendu » garde son propre numero chez TagLibSharp.
                    _ if p.channel_mask().is_some() => wave_format(0xFFFE),
                    WavFormat::PCM => wave_format(1),
                    WavFormat::IEEE_FLOAT => wave_format(3),
                    WavFormat::Other(tag) => wave_format(*tag),
                }),
            };
            Ok((merge([file.id3v2().map(id3v2), file.riff_info().map(riff_info)]), format))
        }
        "aiff" | "aif" => {
            let file = AiffFile::read_from(&mut reader, options())?;
            let p = file.properties();
            let format = Format {
                duration_ms: ms(p.duration()),
                sample_rate: Some(p.sample_rate() as i32),
                channels: Some(p.channels().into()),
                bitrate_kbps: Some(p.audio_bitrate() as i32),
                codec: Some("AIFF Audio".into()),
            };
            Ok((file.id3v2().map(id3v2).unwrap_or_default(), format))
        }
        _ => Err("format sans lecteur de tags".into()),
    }
}

fn ms(duration: std::time::Duration) -> i32 {
    (duration.as_secs_f64() * 1000.0).round_ties_even() as i32
}

/// Plusieurs tags dans un fichier : champ par champ, le premier qui le porte.
fn merge<const N: usize>(tags: [Option<Fields>; N]) -> Fields {
    fn first(a: Option<String>, b: Option<String>) -> Option<String> {
        a.filter(|t| !t.is_empty()).or(b)
    }
    let number = |a: u32, b: u32| if a > 0 { a } else { b };
    tags.into_iter().flatten().fold(Fields::default(), |a, b| Fields {
        title: first(a.title, b.title),
        performers: first(a.performers, b.performers),
        album: first(a.album, b.album),
        album_artists: first(a.album_artists, b.album_artists),
        year: number(a.year, b.year),
        genres: first(a.genres, b.genres),
        publisher: first(a.publisher, b.publisher),
        composers: first(a.composers, b.composers),
        isrc: first(a.isrc, b.isrc),
        bpm: number(a.bpm, b.bpm),
        key: first(a.key, b.key),
        comment: first(a.comment, b.comment),
    })
}

/// Entier sans signe, espaces autour admis (`uint.TryParse`) ; 0 sinon.
fn number(text: &str) -> u32 {
    text.trim_matches(' ').parse().unwrap_or(0)
}

/// Annee en tete d'une date.
pub(super) fn year(date: &str) -> u32 {
    number(text::truncate(date, 4))
}

// ------------------------------------------------------------------ ID3

fn frame<'t>(tag: &'t Id3v2Tag, id: &'static str) -> Option<&'t str> {
    match tag.get(&FrameId::Valid(id.into()))? {
        Frame::Text(frame) => Some(&frame.value),
        _ => None,
    }
}

fn id3v2(tag: &Id3v2Tag) -> Fields {
    let v4 = tag.original_version() == Id3v2Version::V4;
    // Avant la version 2.4, un texte s'arrete au premier zero ; depuis, le zero separe les valeurs.
    let values = |id| -> Vec<&str> {
        let text = frame(tag, id).unwrap_or_default();
        if v4 {
            text.trim_end_matches('\0').split('\0').collect()
        } else {
            text.split('\0').take(1).collect()
        }
    };
    let text = |id| join(values(id)).filter(|t| !t.is_empty());
    // Listes d'avant la 2.4 : separees par une barre oblique (« AC/DC » y devient deux artistes).
    let people = |id| {
        if v4 {
            text(id)
        } else {
            join(values(id)[0].trim_end_matches('/').split('/')).filter(|t| !t.is_empty())
        }
    };
    // Une date de la 2.3 est dans TYER ; lofty a deja converti celle de la 2.2.
    let date = |id| match tag.get(&FrameId::Valid(std::borrow::Cow::Borrowed(id))) {
        Some(Frame::Timestamp(t)) => t.timestamp.to_string(),
        Some(Frame::Text(t)) => t.value.to_string(),
        _ => String::new(),
    };
    let released = if v4 {
        date("TDRC")
    } else {
        Some(date("TYER")).filter(|d| !d.is_empty()).unwrap_or_else(|| date("TDRC"))
    };
    Fields {
        title: text("TIT2"),
        performers: people("TPE1"),
        album: text("TALB"),
        album_artists: people("TPE2"),
        year: if text::len(&released) < 4 { 0 } else { year(&released) },
        genres: if v4 {
            join(values("TCON").into_iter().filter(|g| !g.is_empty()).map(id3v2_genre))
        } else {
            old_genres(values("TCON")[0])
        },
        publisher: text("TPUB"),
        composers: people("TCOM"),
        isrc: text("TSRC"),
        bpm: text("TBPM")
            .and_then(|t| t.trim().replace(',', "").parse::<f64>().ok())
            .map_or(0, |b| b as u32),
        key: text("TKEY"),
        comment: id3v2_comment(tag),
    }
}

/// Le commentaire sans description, sinon le premier.
fn id3v2_comment(tag: &Id3v2Tag) -> Option<String> {
    let comments = || tag.iter().filter_map(|f| if let Frame::Comment(c) = f { Some(c) } else { None });
    comments()
        .find(|c| c.description.is_empty())
        .or_else(|| comments().next())
        .map(|c| c.content.to_string())
}

/// Genre numerote d'un tag ID3 (la liste s'arrete a 147).
fn genre(index: usize) -> Option<&'static str> {
    GENRES[..148].get(index).copied()
}

/// Un genre de la 2.4 : « 17 », « (17)Rock » ou un nom.
fn id3v2_genre(text: &str) -> &str {
    let number = text.strip_prefix('(').and_then(|t| t.split_once(')')).map_or(text, |(n, _)| n);
    number.parse::<u8>().ok().and_then(|n| genre(n.into())).unwrap_or(text)
}

/// Genres d'avant la 2.4 : « (4)(12)Mon genre », « Pop/Rock ».
fn old_genres(mut text: &str) -> Option<String> {
    let mut genres = Vec::new();
    while let Some((number, rest)) = text.strip_prefix('(').and_then(|t| t.split_once(')')) {
        genres.push(number);
        text = rest.trim_start_matches(['/', ' ']);
        // Le nom qui repete le numero : « (17)Rock ».
        if let Some(rest) = number
            .parse::<u8>()
            .ok()
            .and_then(|n| genre(n.into()))
            .and_then(|name| text.strip_prefix(name))
        {
            text = rest.trim_start_matches(['/', ' ']);
        }
    }
    genres.extend(text.split(['/', ';']));
    join(genres.into_iter().filter(|g| !g.is_empty()).map(id3v2_genre))
}

fn id3v1(tag: &Id3v1Tag) -> Fields {
    // Un champ de taille fixe, complete par des espaces.
    let text = |t: &Option<String>| t.as_ref().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
    Fields {
        title: text(&tag.title),
        performers: text(&tag.artist).as_deref().and_then(split_list),
        album: text(&tag.album),
        year: tag.year.map_or(0, Into::into),
        genres: tag.genre.and_then(|g| genre(g.into())).map(str::to_owned),
        comment: text(&tag.comment),
        ..Default::default()
    }
}

// ------------------------------------------------------------------ APE, Vorbis

/// TagLibSharp ne lit d'un tag APE ni l'editeur, ni l'ISRC, ni la tonalite.
fn ape(tag: &ApeTag) -> Fields {
    let text = |key| {
        tag.get(key)
            .and_then(|i| i.text_values())
            .and_then(join)
            .filter(|t: &String| !t.is_empty())
    };
    Fields {
        title: text("Title"),
        performers: text("Artist"),
        album: text("Album"),
        album_artists: text("Album Artist"),
        year: text("Year").as_deref().map_or(0, year),
        genres: text("Genre"),
        composers: text("Composer"),
        bpm: text("BPM").as_deref().map_or(0, decimal),
        comment: text("Comment"),
        ..Default::default()
    }
}

/// Commentaires Vorbis. L'editeur, l'ISRC et la tonalite ne sont lus que dans un FLAC.
fn vorbis(tag: &VorbisComments, flac: bool) -> Fields {
    let first = |key| tag.get(key).filter(|t| !t.is_empty()).map(str::to_owned);
    let all = |key| join(tag.get_all(key)).filter(|t| !t.is_empty());
    let only_flac = |key| flac.then(|| first(key)).flatten();
    Fields {
        title: first("TITLE"),
        performers: all("ARTIST"),
        album: first("ALBUM"),
        album_artists: all("ALBUMARTIST").or_else(|| all("ALBUM ARTIST")).or_else(|| all("ENSEMBLE")),
        year: first("DATE").as_deref().map_or(0, year),
        genres: all("GENRE"),
        publisher: only_flac("ORGANIZATION"),
        composers: all("COMPOSER"),
        isrc: only_flac("ISRC"),
        bpm: first("TEMPO").or_else(|| first("BPM")).as_deref().map_or(0, decimal),
        key: only_flac("INITIALKEY"),
        comment: first("COMMENT"),
    }
}

/// Tempo a virgule, arrondi au pair ; seuls des chiffres et un point sont admis.
fn decimal(text: &str) -> u32 {
    let digits = text.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    if digits {
        text.parse::<f64>().map_or(0, |v| v.round_ties_even() as u32)
    } else {
        0
    }
}

// ------------------------------------------------------------------ MP4, RIFF

fn mp4(tag: &Ilst) -> Fields {
    let list = |ident: &AtomIdent<'_>| {
        let texts = tag.get(ident)?.data().filter_map(|d| match d {
            AtomData::UTF8(t) | AtomData::UTF16(t) => split_list(t),
            _ => None,
        });
        join(texts).filter(|t| !t.is_empty())
    };
    let four = |name: &[u8; 4]| list(&AtomIdent::Fourcc(*name));
    // Un texte seul s'arrete au premier point-virgule.
    let single = |name: &[u8; 4]| {
        let text = tag.get(&AtomIdent::Fourcc(*name))?.data().find_map(|d| {
            if let AtomData::UTF8(t) | AtomData::UTF16(t) = d {
                Some(t)
            } else {
                None
            }
        })?;
        text.split(';').next().map(|t| t.trim().to_owned())
    };
    let itunes = |name: &str| {
        let atom = tag.into_iter().find(|a| {
            matches!(a.ident(), AtomIdent::Freeform { mean, name: n } if text::eq_ignore_case(mean, "com.apple.iTunes") && text::eq_ignore_case(n, name))
        });
        atom?
            .data()
            .find_map(|d| if let AtomData::UTF8(t) = d { Some(t.clone()) } else { None })
    };
    let number = |name: &[u8; 4]| {
        tag.get(&AtomIdent::Fourcc(*name)).and_then(|a| {
            a.data().find_map(|d| match d {
                AtomData::SignedInteger(v) => u32::try_from(*v).ok(),
                AtomData::UnsignedInteger(v) => Some(*v),
                AtomData::Unknown { data, .. } => Some(data.iter().take(4).fold(0, |n, b| n << 8 | u32::from(*b))),
                _ => None,
            })
        })
    };
    Fields {
        title: single(b"\xa9nam"),
        performers: four(b"\xa9ART"),
        album: single(b"\xa9alb"),
        album_artists: four(b"aART"),
        year: single(b"\xa9day").as_deref().map_or(0, year),
        // Genre des vieux fichiers iTunes : le numero ID3, a partir de 1.
        genres: four(b"\xa9gen").or_else(|| genre((number(b"gnre")? as usize).checked_sub(1)?).map(str::to_owned)),
        publisher: itunes("publisher"),
        composers: four(b"\xa9wrt"),
        isrc: itunes("ISRC"),
        bpm: number(b"tmpo").unwrap_or(0),
        key: itunes("initialkey"),
        comment: single(b"\xa9cmt"),
    }
}

/// Les cles sont celles de TagLibSharp : l'artiste est dans ISTR et l'artiste de l'album dans IART.
fn riff_info(tag: &RiffInfoList) -> Fields {
    let text = |key| tag.get(key).map(str::to_owned).filter(|t| !t.is_empty());
    Fields {
        title: text("INAM"),
        performers: text("ISTR"),
        album: text("DIRC"),
        album_artists: text("IART"),
        year: text("ICRD").as_deref().map_or(0, number),
        genres: text("IGNR"),
        composers: text("IWRI"),
        comment: text("ICMT"),
        ..Default::default()
    }
}
