//! Native media construction and serialized layouts used by the GIF star
//! overlay.

use iced_x86::{Instruction, Mnemonic, OpKind, Register};

mod debug;
pub(crate) mod flow;

use self::flow::{Abi, Body, Flow, Val, decode};
use crate::{
    Found,
    index::{Func, Index, Isa, Native, Op, Reg},
    locate::{self, header, serde_layout},
    only,
};

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct FavoriteMedia {
    pub build: usize,
    /// `None` where the client inlines the constructor into the favorite
    /// builder (Stable 2.0.101652): no function to call.
    pub string_from_slice: Option<usize>,
    pub accessory: usize,
    pub gif_format: u8,
    pub animated_call: usize,
    /// The embed media helper's call to the same animated format test, which
    /// decides for linked images.
    pub embed_animated_call: usize,
    pub render: usize,
    /// The media click wrapper `(ctx, !playing, captures)`; on Stable
    /// 2.0.101652, which inlines it, the wrapper's body `(ctx, &captures)`,
    /// whose captures start with a pointer to the `!playing` byte.
    pub clickable: usize,
    pub animation: usize,
    pub item_size: usize,
    pub url: usize,
    pub favorite: usize,
    pub width: usize,
    pub height: usize,
    pub kind: usize,
    pub image_kind: u8,
    pub gif: GifLayout,
    /// `None` where no inline video player reaches the GIF accessory (2.0.x
    /// draws the star only on animated media): no video star there, and no
    /// poster star, which builds on it.
    pub video: Option<VideoStar>,
    /// `None` where the poster's video builder takes a shape the locator does
    /// not know, leaving the other stars on.
    pub poster: Option<PosterStar>,
}

/// `GifFavorite { url: String, src: String, width: u32, height: u32, video:
/// bool }`'s field offsets and size.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct GifLayout {
    pub url: usize,
    pub src: usize,
    pub width: usize,
    pub height: usize,
    pub video: usize,
    /// 2.0.x's optional `gif_src` (`None` is the `String` capacity niche),
    /// which a `GifFavorite` built from scratch must hold too.
    pub gif_src: Option<usize>,
    pub size: usize,
}

/// Room the runtime reserves for a `GifFavorite` it builds.
pub const GIF_CAP: usize = 0x80;

impl GifLayout {
    fn new([url, src, width, height, video]: [usize; 5], gif_src: Option<usize>) -> Found<Self> {
        let mut fields = vec![(url, 24), (src, 24), (width, 4), (height, 4), (video, 1)];
        fields.extend(gif_src.map(|at| (at, 24)));
        let size = fields
            .iter()
            .map(|&(at, len)| at + len)
            .max()
            .unwrap_or_default()
            .next_multiple_of(8);
        validate_ranges(size, &mut fields)?;
        if size > GIF_CAP {
            return Err(format!("GifFavorite is {size:#x} bytes"));
        }
        Ok(Self {
            url,
            src,
            width,
            height,
            video,
            gif_src,
            size,
        })
    }
}

pub fn favorite_media(ix: &Index<'_>) -> Found<FavoriteMedia> {
    let abi = Abi::of(ix.isa)?;
    let Layouts {
        url,
        favorite,
        kind,
        animation,
        width,
        height,
        gif,
        kind_debug,
    } = match serialized_layouts(ix) {
        Ok(found) => found,
        Err(why) => debug_layouts(ix).map_err(|debug| format!("{why}; {debug}"))?,
    };

    let (build, attachment, test) = media_builder(ix, &gif)?;
    let string_from_slice = string_constructor(ix, abi, attachment)?;
    let (animated_call, embed_animated_call) = animated_checks(ix, build, test)?;
    let selector = accessory_selector(ix, abi)?;
    let (accessory, gif_format) = (selector.target, selector.format);
    let video = video_star(ix, abi, &selector)?;
    let render = attachment_renderer(ix, animation)?;
    let poster = video
        .as_ref()
        .and_then(|video| poster_star(ix, abi, render, video).ok());
    let clickable = clickable_wrapper(ix, abi, render)?;
    let item_size = item_stride(ix, abi, build)?;
    let image_kind = media_kind(ix, b"image", kind_debug)?;
    validate_ranges(
        item_size,
        &mut [
            (url, 24),
            (favorite, gif.size),
            (width, 8),
            (height, 8),
            (kind, 1),
            (animation, 24),
        ],
    )?;
    Ok(FavoriteMedia {
        build: build.start,
        string_from_slice,
        accessory,
        gif_format,
        animated_call,
        embed_animated_call,
        render,
        clickable,
        animation,
        item_size,
        url,
        favorite,
        width,
        height,
        kind,
        image_kind,
        gif,
        video,
        poster,
    })
}

/// The `MediaItem` and `GifFavorite` field offsets.
struct Layouts {
    url: usize,
    favorite: usize,
    kind: usize,
    animation: usize,
    width: usize,
    height: usize,
    gif: GifLayout,
    /// `MediaKind`'s `Debug` formatter, where the layouts come from `Debug`.
    kind_debug: Option<usize>,
}

/// The layouts from the two types' `Serialize`, up to 2.0.100825.
fn serialized_layouts(ix: &Index<'_>) -> Found<Layouts> {
    let fields = serde_layout::serializer(
        ix,
        b"MediaItem",
        &[b"url", b"kind", b"playable", b"gif_favorite"],
    )?
    .steps();
    let field = |name: &[u8]| serde_layout::offset(ix, &fields, name);
    let (url, favorite, kind, animation) = (
        field(b"url")?,
        field(b"gif_favorite")?,
        field(b"kind")?,
        field(b"animation")?,
    );
    let (width, height) = (field(b"width")?, field(b"height")?);
    let names: [&[u8]; 5] = [b"url", b"src", b"width", b"height", b"video"];
    let gif_fields = serde_layout::serializer(ix, b"GifFavorite", &names)?.steps();
    let mut offsets = [0; 5];
    for (offset, name) in offsets.iter_mut().zip(names) {
        *offset = serde_layout::offset(ix, &gif_fields, name)?;
    }
    let gif = GifLayout::new(offsets, None)?;
    let string = serde_layout::field_serializer(ix, &gif_fields, b"url")?;
    if serde_layout::field_serializer(ix, &fields, b"url")? != string
        || serde_layout::field_serializer(ix, &gif_fields, b"src")? != string
        || !serde_layout::serializes_string(ix, string)?
    {
        return Err("MediaItem and GifFavorite URLs are not one String layout".to_owned());
    }
    if !fields.windows(4).any(|window| {
        matches!(window[0].op, Op::Load { reg, offset, size: 8, .. }
         if usize::try_from(offset).ok() == Some(favorite)
            && window[1..].iter().any(|s| matches!(s.op,
               Op::Cmp { reg: compared, value: u64::MAX } if compared == reg)))
    }) {
        return Err("MediaItem optional String niche changed".to_owned());
    }
    Ok(Layouts {
        url,
        favorite,
        kind,
        animation,
        width,
        height,
        gif,
        kind_debug: None,
    })
}

/// The layouts from the two types' `Debug`, which 2.0.x derives instead. The
/// URLs share one `String` vtable; `GifFavorite` gained `gif_src`, formatted
/// as something else (an optional `String`).
fn debug_layouts(ix: &Index<'_>) -> Found<Layouts> {
    let item = debug::fields(
        ix,
        b"MediaItem",
        &["url", "kind", "playable", "gif_favorite"],
    )?;
    let gif_fields = debug::fields(ix, b"GifFavorite", &["url", "src", "video"])?;
    let field = |name| debug::offset(&item, name);
    let gif_field = |name| debug::offset(&gif_fields, name);
    let known = ["url", "src", "width", "height", "video", "gif_src"];
    if let Some(other) = gif_fields
        .iter()
        .find(|f| !known.contains(&f.name.as_str()))
    {
        return Err(format!(
            "GifFavorite has a field {} the stars do not fill",
            other.name
        ));
    }
    let gif_src = gif_fields
        .iter()
        .any(|f| f.name == "gif_src")
        .then(|| gif_field("gif_src"))
        .transpose()?;
    let gif = GifLayout::new(
        [
            gif_field("url")?,
            gif_field("src")?,
            gif_field("width")?,
            gif_field("height")?,
            gif_field("video")?,
        ],
        gif_src,
    )?;
    let string = debug::formatter(ix, &gif_fields, "url")?;
    if debug::formatter(ix, &gif_fields, "src")? != string
        || debug::formatter(ix, &item, "url")? != string
    {
        return Err("MediaItem and GifFavorite URLs are not one String layout".to_owned());
    }
    Ok(Layouts {
        url: field("url")?,
        favorite: field("gif_favorite")?,
        kind: field("kind")?,
        animation: field("animation")?,
        width: field("width")?,
        height: field("height")?,
        gif,
        kind_debug: Some(debug::formatter(ix, &item, "kind")?),
    })
}

/// Why a build has no video star, nor the poster star that builds on it.
pub const NO_VIDEO_STAR: &str = "no inline video GIF star on this build";

/// Room the runtime reserves for the video player's root `Div` while it adds
/// the star to it.
pub const VIDEO_DIV_CAP: usize = 0x200;

/// Discord's video component and the parts of its render that add the GIF
/// star to the inline player, whose own branch never draws one.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct VideoStar {
    /// `render(out, component, window, cx)`.
    pub render: usize,
    /// The player branch's `into_any(out, root)` call.
    pub finish: usize,
    /// `children(out, root, Option<AnyElement>)`, moving `root` into `out`.
    pub children: usize,
    pub div_size: usize,
    /// Component offsets: the accessory context, whose `no_accessory` tag
    /// means Discord draws none, the optional `GifFavorite`, the media id, the
    /// source `String` and the `f32` width then height.
    pub context: usize,
    pub no_accessory: u32,
    pub favorite: usize,
    pub id: usize,
    pub src: usize,
    pub size: usize,
}

/// The render's return slot and component, after the hidden return pointer.
const SRET: usize = 0;
const COMPONENT: usize = 1;

/// The other caller of the star selector besides the animated media render,
/// which passes it `(out, &component.context, component.favorite,
/// component.id, ...)`.
fn video_star(ix: &Index<'_>, abi: Abi, selector: &Selector) -> Found<Option<VideoStar>> {
    let (render, select) = match selector.via {
        None => {
            let sites = ix
                .call_sites(selector.target)
                .into_iter()
                .filter_map(|site| Some((ix.function(site)?.start, site)))
                .filter(|&(start, _)| start != selector.render)
                .collect();
            only(sites, "video accessory callers")?
        }
        Some(via) => match video_dyn_call(ix, via.slot)? {
            Some(call) => call,
            None => return Ok(None),
        },
    };
    let body = Body::at(ix, abi, render).ok_or("video render is unreadable")?;
    let flow = body.flow(ix);
    let call = flow
        .calls
        .iter()
        .find(|c| body.code[c.index].ip() == select as u64)
        .ok_or("video accessory call is not an instruction")?;
    let field_addr = |n| match call.int(n) {
        Some(Val::FieldAddr(COMPONENT, at)) => Some(at),
        _ => None,
    };
    let context = field_addr(1).ok_or("video accessory has no context")?;
    let favorite = field_addr(2).ok_or("video accessory has no metadata")?;
    let Some(Val::Frame(out)) = call.int(0) else {
        return Err("video accessory has no slot".to_owned());
    };
    let Some(Val::Field(COMPONENT, id)) = call.int(3) else {
        return Err("video accessory id is not a field".to_owned());
    };
    let tested = flow
        .compares
        .iter()
        .find(|c| c.value == Some(Val::Field(COMPONENT, context)))
        .and_then(|c| u32::try_from(c.imm?).ok());
    let no_accessory = match (tested, selector.via) {
        (Some(tag), _) => tag,
        // 2.0.x: the trait method's wrapper tests its context (`self`) instead.
        (None, Some(via)) => wrapper_tag(ix, abi, via.wrapper)?,
        (None, None) => return Err("video render does not test its context".to_owned()),
    };
    let (finish, children) = player_finish(&body, &flow, out)?;
    let (src, size) = media_args(&flow, id)?;
    Ok(Some(VideoStar {
        render,
        finish,
        children,
        div_size: div_size(ix, children)?,
        context: at_offset(context)?,
        no_accessory,
        favorite: at_offset(favorite)?,
        id: at_offset(id)?,
        src,
        size,
    }))
}

fn at_usize(value: u64) -> Found<usize> {
    usize::try_from(value).map_err(|_| format!("{value:#x} is out of range"))
}

fn at_offset(value: i64) -> Found<usize> {
    usize::try_from(value).map_err(|_| format!("{value:#x} is not a field offset"))
}

/// The source `String` and the `f32` width, height and radius one of the
/// render's calls takes: the String's pointer and length as consecutive
/// integer arguments, the floats as consecutive float arguments. The media
/// id travels next to a pointer the same way, so no String holds it. Only the
/// calls taking the size are searched for the String, since the stack
/// arguments read past a call's own can hold stale field copies (Linux
/// 2.0.100825).
fn media_args(flow: &Flow, id: i64) -> Found<(usize, usize)> {
    let field = |v: Option<Val>| match v {
        Some(Val::Field(COMPONENT, at)) => Some(at),
        _ => None,
    };
    let sized = |c: &flow::Call| {
        c.floats()
            .windows(3)
            .filter_map(|w| {
                let width = field(w[0])?;
                (field(w[1]) == Some(width + 4) && field(w[2]) == Some(width + 8)).then_some(width)
            })
            .collect::<Vec<_>>()
    };
    let size = only(flow.calls.iter().flat_map(sized).collect(), "video sizes")?;
    let src = flow
        .calls
        .iter()
        .filter(|c| sized(c).contains(&size))
        .flat_map(|c| c.ints().windows(2))
        .filter_map(|w| {
            let (ptr, len) = (field(w[0])?, field(w[1])?);
            (len == ptr + 8 && id != len)
                .then(|| ptr.checked_sub(8))
                .flatten()
        })
        .collect();
    Ok((at_offset(only(src, "video sources")?)?, at_offset(size)?))
}

/// The render's `into_any(out, root)` calls on its return slot each follow
/// a `children` call. The animated branch's pushes the accessory from the
/// selector's `out` slot; the player branch's never reads it.
fn player_finish(body: &Body, flow: &Flow, out: i64) -> Found<(usize, usize)> {
    let mut player = Vec::new();
    let mut animated = 0;
    for (at, call) in flow.calls.iter().enumerate() {
        if call.int(0) != Some(Val::Arg(SRET)) || !matches!(call.int(1), Some(Val::Frame(_))) {
            continue;
        }
        let (Some(earlier), Some(last)) = (
            at.checked_sub(2).and_then(|n| flow.calls.get(n)),
            at.checked_sub(1).and_then(|n| flow.calls.get(n)),
        ) else {
            continue;
        };
        if (earlier.index..last.index).any(|n| body.slot(n) == Some(out)) {
            animated += 1;
        } else {
            player.push((body.code[call.index].ip(), last.target));
        }
    }
    if animated != 1 {
        return Err(format!("{animated} animated video finishes"));
    }
    let (finish, children) = crate::one("video player finish", &player)?;
    Ok((
        at_usize(finish)?,
        children.ok_or("video children call has no target")?,
    ))
}

/// `children` moves the root with one fixed-size copy, its length in the
/// third integer argument register.
fn div_size(ix: &Index<'_>, children: usize) -> Found<usize> {
    let len = ix.isa.arg(2).ok_or("no third argument register")?;
    let sizes = ix
        .function(children)
        .filter(|func| func.size() <= 256)
        .ok_or("video children is not a small function")?
        .steps()
        .iter()
        .filter_map(|s| match s.op {
            Op::Imm { reg, value }
                if reg == len && matches!(s.native, Native::X86(Mnemonic::Mov)) =>
            {
                usize::try_from(value).ok()
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    match sizes[..] {
        [size] if size <= VIDEO_DIV_CAP => Ok(size),
        _ => Err(format!("video root copies {sizes:?} bytes")),
    }
}

/// `MediaKind`'s discriminant for `name`, from its one serializer that also
/// names `embed_thumbnail`.
/// On 2.0.x, from `MediaKind`'s `Debug` formatter `kind_debug`, which `MediaItem`'s names.
fn media_kind(ix: &Index<'_>, name: &[u8], kind_debug: Option<usize>) -> Found<u8> {
    serialized_media_kind(ix, name).or_else(|why| {
        let fmt = kind_debug.ok_or_else(|| format!("{why}; no MediaKind Debug"))?;
        debug::variant(ix, fmt, &debug_variant_name(name))
            .map_err(|debug| format!("{why}; {debug}"))
    })
}

/// The `Debug` name of serde variant `name`: `embed_thumbnail` is `EmbedThumbnail`.
fn debug_variant_name(name: &[u8]) -> String {
    String::from_utf8_lossy(name)
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect()
}

/// [`media_kind`] from the serializer that also names `embed_thumbnail`, up to 2.0.100825.
fn serialized_media_kind(ix: &Index<'_>, name: &[u8]) -> Found<u8> {
    let kinds = serde_layout::serializers(ix, b"MediaKind", &[])?
        .into_iter()
        .filter(|func| {
            func.steps().iter().any(|s| {
                matches!(s.op, Op::Addr { target, .. }
               if ix.image.read(target, 15) == Some(b"embed_thumbnail"))
            })
        })
        .collect::<Vec<_>>();
    let value = serde_layout::variant(ix, crate::one("MediaKind serializer", &kinds)?, name)?;
    u8::try_from(value).map_err(|_| format!("MediaKind discriminant {value} is not a byte"))
}

fn validate_ranges(size: usize, ranges: &mut [(usize, usize)]) -> Found<()> {
    ranges.sort_unstable_by_key(|&(start, _)| start);
    let mut end = 0;
    for &(start, len) in ranges.iter() {
        if start < end {
            return Err("media fields overlap".to_owned());
        }
        end = start
            .checked_add(len)
            .filter(|&end| end <= size)
            .ok_or("media fields extend outside their allocation")?;
    }
    Ok(())
}

/// The GIF accessory selector, its GIF format, the animated media renderer that reaches it and,
/// on builds that reach it through a trait object, how.
struct Selector {
    target: usize,
    format: u8,
    render: usize,
    via: Option<Via>,
}

/// A trait method the renders call through its vtable: the slot, and the method, a small wrapper
/// that tests its context (`self`) and calls the selector with the same arguments.
#[derive(Clone, Copy)]
struct Via {
    slot: i64,
    wrapper: usize,
}

/// The GIF accessory selector: a callee of the animated media renderer up to 2.0.100825, the
/// one selector-shaped function behind a trait method the renderer calls through a vtable since.
fn accessory_selector(ix: &Index<'_>, abi: Abi) -> Found<Selector> {
    let render = ix.literal(b"media-anim-").one("animated media renderer")?;
    let selectors = render
        .calls()
        .into_iter()
        .filter_map(|target| Some((target, accessory_format(ix, abi, ix.function(target)?)?)))
        .collect::<Vec<_>>();
    if !selectors.is_empty() {
        let (target, format) = only(selectors, "GIF accessory selectors")?;
        return Ok(Selector {
            target,
            format,
            render: render.start,
            via: None,
        });
    }
    let slots = dyn_calls(ix, &render)
        .into_iter()
        .map(|(_, slot)| slot)
        .collect::<Vec<_>>();
    if slots.is_empty() {
        return Err("GIF accessory selectors matched 0 times, no vtable calls".to_owned());
    }
    // The selector compares its format byte, a stack argument (Win64) or `r8b` (System V, its
    // fifth integer argument), with an immediate early on.
    let format_reg = abi.reg(4);
    let sysv = ix.isa == (Isa::X86_64 { win64: false });
    let candidates = ix.heads(12, |head| {
        head.iter().any(|step| {
            if sysv {
                return matches!(step.native, Native::X86(Mnemonic::Cmp))
                    && ix
                        .image
                        .read(step.at, usize::from(step.len))
                        .is_some_and(|code| {
                            let insn =
                                iced_x86::Decoder::with_ip(64, code, step.at as u64, 0).decode();
                            insn.op0_kind() == OpKind::Register
                                && insn.op0_register().size() == 1
                                && insn.op0_register().full_register() == format_reg
                                && insn.op1_kind() == OpKind::Immediate8
                        });
            }
            matches!(step.op, Op::CmpMem { base, size: 1, .. } if base == ix.isa.sp())
        })
    });
    let found = candidates
        .iter()
        .filter_map(|func| {
            let format = accessory_format(ix, abi, *func)?;
            let [wrapper] = func
                .callers()
                .iter()
                .map(|caller| caller.start)
                .collect::<Vec<_>>()[..]
            else {
                return None;
            };
            let slot = slots
                .iter()
                .copied()
                .find(|&slot| in_vtable_slot(ix, wrapper, slot))?;
            Some((func.start, format, slot, wrapper))
        })
        .collect::<Vec<_>>();
    let [(target, format, slot, wrapper)] = found[..] else {
        return Err(format!(
            "GIF accessory selectors behind a vtable matched {} times",
            found.len()
        ));
    };
    Ok(Selector {
        target,
        format,
        render: render.start,
        via: Some(Via { slot, wrapper }),
    })
}

/// Whether some vtable holds `func` at byte offset `slot`: a word pointing to it whose vtable,
/// `slot` bytes before, opens with a drop function and a plausible size and alignment.
fn in_vtable_slot(ix: &Index<'_>, func: usize, slot: i64) -> bool {
    let Ok(slot) = usize::try_from(slot) else {
        return false;
    };
    ix.image
        .find_data(&func.to_le_bytes())
        .into_iter()
        .filter_map(|at| at.checked_sub(slot))
        .any(|vtable| {
            let word = |n: usize| ix.image.read_usize(vtable + 8 * n);
            word(0).is_some_and(|drop| ix.image.is_code(drop))
                && word(1).is_some_and(|size| size < 0x1_0000)
                && word(2).is_some_and(|align| align.is_power_of_two() && align <= 64)
        })
}

/// The calls `func` makes through a vtable slot, with each call's address: a call through
/// Windows' control-flow-guard dispatch pointer (a `jmp rax`), its `rax` loaded from
/// `[vtable + slot]` directly or through one register move. System V needs no guard: the slot
/// is called in place, or, where the arguments are set up after its load (Linux 2.0.101989),
/// through the register it was loaded into. The vtable itself may sit in `rbp` there (Linux
/// Canary 2.0.102113), which only a function with a frame pointer keeps for its frame.
fn dyn_calls(ix: &Index<'_>, func: &Func<'_>) -> Vec<(usize, i64)> {
    let Some(code) = decode(ix, *func) else {
        return Vec::new();
    };
    let dispatches = |insn: &Instruction| {
        insn.flow_control() == iced_x86::FlowControl::IndirectCall
            && insn.is_ip_rel_memory_operand()
            && usize::try_from(insn.ip_rel_memory_address())
                .ok()
                .and_then(|slot| ix.image.read_usize(slot))
                .and_then(|target| ix.image.read(target, 2))
                == Some(&[0xFF, 0xE0][..])
    };
    let mut loaded = std::collections::HashMap::<Register, i64>::new();
    let mut found = Vec::new();
    let mut info = iced_x86::InstructionInfoFactory::new();
    // System V calls a method straight through its slot: `call [rax + slot]`.
    let sysv = ix.isa == (Isa::X86_64 { win64: false });
    let framed = !sysv || flow::frames_rbp(&code);
    let on_frame = |base: Register| base == Register::RSP || (framed && base == Register::RBP);
    for insn in &code {
        if sysv
            && insn.flow_control() == iced_x86::FlowControl::IndirectCall
            && insn.op0_kind() == OpKind::Memory
            && !insn.is_ip_rel_memory_operand()
            && insn.memory_index() == Register::None
            && insn.memory_base() != Register::None
            && !on_frame(insn.memory_base())
        {
            found.push((
                insn.ip() as usize,
                insn.memory_displacement64().cast_signed(),
            ));
            loaded.clear();
            continue;
        }
        // `mov r10, [vtable + slot]`, the arguments, `call r10`.
        if sysv
            && insn.flow_control() == iced_x86::FlowControl::IndirectCall
            && insn.op0_kind() == OpKind::Register
        {
            if let Some(&slot) = loaded.get(&insn.op0_register()) {
                found.push((insn.ip() as usize, slot));
            }
            loaded.clear();
            continue;
        }
        if sysv && flow::is_call(insn) {
            // What a call may clobber no longer holds the slot.
            loaded.retain(|reg, _| !crate::x86::Abi::SysV.volatile().contains(reg));
        }
        if dispatches(insn) {
            if let Some(&slot) = loaded.get(&Register::RAX) {
                found.push((insn.ip() as usize, slot));
            }
            loaded.clear();
            continue;
        }
        let is_mov = insn.mnemonic() == Mnemonic::Mov && insn.op0_kind() == OpKind::Register;
        let value = if is_mov && insn.op1_kind() == OpKind::Memory {
            (!insn.is_ip_rel_memory_operand()
                && insn.memory_index() == Register::None
                && !on_frame(insn.memory_base())
                && insn.memory_size().size() == 8)
                .then(|| insn.memory_displacement64().cast_signed())
        } else if is_mov && insn.op1_kind() == OpKind::Register {
            loaded.get(&insn.op1_register().full_register()).copied()
        } else {
            None
        };
        for used in info.info(insn).used_registers() {
            if matches!(
                used.access(),
                iced_x86::OpAccess::Write | iced_x86::OpAccess::ReadWrite
            ) {
                loaded.remove(&used.register().full_register());
            }
        }
        if let Some(slot) = value {
            loaded.insert(insn.op0_register().full_register(), slot);
        }
    }
    found
}

/// The video render's call of the accessory trait method at `slot`: the render is the one
/// function that loads the video view's type name and its tile id format and calls through
/// that slot once.
/// `None` when no render does: 2.0.101321 and 2.0.101329's video renders make no call at that
/// slot (none of the image's 540 calls through a `+0x70` vtable slot is in a video function).
fn video_dyn_call(ix: &Index<'_>, slot: i64) -> Found<Option<(usize, usize)>> {
    let found: Vec<(usize, usize)> = ix
        .literal(b"discord_desktop_media_viewer::video::VideoView")
        .iter()
        .filter(|func| loads_prefix(ix, func, b"{}-tile"))
        .filter_map(|func| {
            let calls = dyn_calls(ix, func)
                .into_iter()
                .filter(|&(_, at)| at == slot)
                .collect::<Vec<_>>();
            match calls[..] {
                [(site, _)] => Some((func.start, site)),
                _ => None,
            }
        })
        .collect();
    if found.is_empty() {
        return Ok(None);
    }
    only(found, "video renders calling the accessory method").map(Some)
}

/// The context tag the wrapper `cmp dword [self], tag` refuses: no accessory.
fn wrapper_tag(ix: &Index<'_>, abi: Abi, wrapper: usize) -> Found<u32> {
    let body = Body::at(ix, abi, wrapper).ok_or("accessory wrapper is unreadable")?;
    let flow = body.flow(ix);
    let tags = flow
        .compares
        .iter()
        .filter(|c| c.value == Some(Val::Field(1, 0)) && c.size == 4)
        .filter_map(|c| u32::try_from(c.imm?).ok())
        .collect();
    only(tags, "accessory wrapper context tests")
}

/// Discord's attachment media renderer. Its thirteenth argument asks for
/// animated playback, the only route to the animated component that draws the
/// GIF star; without it every item becomes a plain image.
fn attachment_renderer(ix: &Index<'_>, animation: usize) -> Found<usize> {
    Ok(ix
        .literal(b"media-{}")
        .filter(|func| renderer_abi(ix, *func, animation))
        .one("attachment media renderer")?
        .start)
}

/// The renderer's media wrapper takes `!playing` as its first byte argument:
/// media playing inline get no click to open the viewer. Found in the
/// renderer's wrapper closure as the call after loading the playback flag's
/// byte into that argument's register and inverting it with `xor reg, 1`.
fn clickable_wrapper(ix: &Index<'_>, abi: Abi, render: usize) -> Found<usize> {
    let flag = abi.reg(1);
    let writes = |insn: &Instruction| {
        insn.op0_kind() == OpKind::Register && insn.op0_register().full_register() == flag
    };
    let render = ix
        .function(render)
        .ok_or("attachment renderer is not a function")?;
    let found = render
        .calls()
        .into_iter()
        .filter_map(|callee| {
            let code = ix
                .function(callee)
                .filter(|func| func.size() <= 1024)
                .and_then(|func| decode(ix, func))?;
            code.iter().enumerate().find_map(|(at, load)| {
                let loads_byte = writes(load)
                    && load.op1_kind() == OpKind::Memory
                    && load.memory_size().size() == 1
                    && matches!(load.mnemonic(), Mnemonic::Mov | Mnemonic::Movzx);
                if !loads_byte {
                    return None;
                }
                let rest = &code[at + 1..];
                let invert = rest.iter().position(|i| writes(i) || flow::is_call(i))?;
                let inverts = rest[invert].mnemonic() == Mnemonic::Xor
                    && writes(&rest[invert])
                    && rest[invert].try_immediate(1).is_ok_and(|imm| imm == 1);
                if !inverts {
                    return None;
                }
                // The flag must still be in its register at the next call.
                let rest = &rest[invert + 1..];
                let call = rest.iter().position(|i| writes(i) || flow::is_call(i))?;
                flow::callee(ix, &rest[call])
            })
        })
        .collect::<Vec<_>>();
    if found.is_empty() {
        return inlined_clickable(ix, render);
    }
    only(found, "attachment media click wrappers")
}

/// Stable 2.0.101652 (task 2.4.34) inlines the small wrapper into the closure:
/// the closure inverts the playback flag's byte in a scratch register, stores
/// it into the captures it hands on (`mov byte [mem], reg`) and calls the
/// wrapper's body itself, which reads `!playing` through its second argument
/// rather than as a byte argument. The body is what this returns there.
fn inlined_clickable(ix: &Index<'_>, render: Func<'_>) -> Found<usize> {
    let found = render
        .calls()
        .into_iter()
        .filter_map(|callee| {
            let code = ix
                .function(callee)
                .filter(|func| func.size() <= 1024)
                .and_then(|func| decode(ix, func))?;
            code.iter().enumerate().find_map(|(at, load)| {
                let loads_byte = load.op0_kind() == OpKind::Register
                    && load.op1_kind() == OpKind::Memory
                    && load.memory_size().size() == 1
                    && matches!(load.mnemonic(), Mnemonic::Mov | Mnemonic::Movzx);
                if !loads_byte {
                    return None;
                }
                let reg = load.op0_register().full_register();
                let writes = |insn: &Instruction| {
                    insn.op0_kind() == OpKind::Register
                        && insn.op0_register().full_register() == reg
                };
                let rest = &code[at + 1..];
                let invert = rest.iter().position(|i| writes(i) || flow::is_call(i))?;
                let inverts = rest[invert].mnemonic() == Mnemonic::Xor
                    && writes(&rest[invert])
                    && rest[invert].try_immediate(1).is_ok_and(|imm| imm == 1);
                if !inverts {
                    return None;
                }
                let rest = &rest[invert + 1..];
                let store = rest.iter().position(|i| {
                    writes(i)
                        || flow::is_call(i)
                        || (i.mnemonic() == Mnemonic::Mov
                            && i.op0_kind() == OpKind::Memory
                            && i.memory_size().size() == 1
                            && i.op1_kind() == OpKind::Register
                            && i.op1_register().full_register() == reg)
                })?;
                if rest[store].op0_kind() != OpKind::Memory {
                    return None;
                }
                let rest = &rest[store + 1..];
                let call = rest.iter().position(flow::is_call)?;
                flow::callee(ix, &rest[call])
            })
        })
        .collect();
    only(found, "attachment media click bodies")
}

/// The renderer takes seventeen arguments (eighteen on Stable 2.0.101989),
/// three of them floats: it reads the last from the stack, a byte from the
/// thirteenth (the playback flag) and tests the `MediaItem`'s optional
/// animation.
fn renderer_abi(ix: &Index<'_>, func: Func<'_>, animation: usize) -> bool {
    let (ints, play) = match ix.isa {
        Isa::X86_64 { win64: true } => (17, 0x68),
        _ => (14, 0x20),
    };
    let steps = func.steps();
    let mut reads_play = false;
    crate::index::flow::walk(ix.isa, &steps, |_, step, vals| {
        if let Op::Load {
            base,
            offset,
            size: 1,
            ..
        } = step.op
            && let crate::index::flow::Val::Stack(at) = vals[usize::from(base)]
        {
            reads_play |= at + offset == play && matches!(step.native, Native::X86(Mnemonic::Mov));
        }
    });
    // Stable 2.0.101989 takes one more byte argument after the sixteenth.
    reads_play
        && locate::stack_arity(ix, &func).is_some_and(|n| n == ints || n == ints + 1)
        && steps.iter().any(|s| {
            matches!(s.op, Op::CmpMem { offset, size: 8, value: u64::MAX, .. }
            if usize::try_from(offset).ok() == Some(animation))
        })
}

/// The selector `(out, window, metadata, id, format, allowed, selected,
/// context)` draws nothing unless `format` is the GIF one it compares with,
/// returns an empty accessory for null metadata, and otherwise hands its
/// arguments but the format and visibility on to the accessory's builder.
fn accessory_format(ix: &Index<'_>, abi: Abi, func: Func<'_>) -> Option<u8> {
    const OUT: usize = 0;
    const METADATA: usize = 2;
    const FORMAT: usize = 4;
    const SELECTED: usize = 6;
    const CONTEXT: usize = 7;
    if func.size() > 256 {
        return None;
    }
    let body = Body::new(ix, abi, func)?;
    let flow = body.flow(ix);
    let branch = |n: usize, mnemonic| {
        body.code
            .get(n + 1)
            .filter(|insn| insn.mnemonic() == mnemonic)
            .map(Instruction::near_branch_target)
    };
    let gate = flow.compares.iter().find(|c| {
        c.value == Some(Val::Arg(FORMAT)) && c.size == 1 && branch(c.index, Mnemonic::Jne).is_some()
    })?;
    let skipped = branch(gate.index, Mnemonic::Jne)?;
    let forwards = flow.calls.iter().any(|c| {
        (0..4).all(|n| c.int(n) == Some(Val::Arg(n)))
            && c.int(4) == Some(Val::Arg(SELECTED))
            && c.int(5) == Some(Val::Arg(CONTEXT))
    });
    let null = flow.compares.iter().any(|c| {
        c.imm.is_none()
            && c.value == Some(Val::Arg(METADATA))
            && branch(c.index, Mnemonic::Je) == Some(skipped)
    });
    let empty = flow.stores.iter().any(|s| {
        body.code[s.index].ip() == skipped
            && s.base == Some(Val::Arg(OUT))
            && s.offset == 0
            && s.size == 8
            && s.value == 0
    });
    (forwards && null && empty)
        .then(|| u8::try_from(gate.imm?).ok())
        .flatten()
}

fn loads_prefix(ix: &Index<'_>, func: &Func<'_>, prefix: &[u8]) -> bool {
    func.loads()
        .into_iter()
        .any(|at| ix.image.read(at, prefix.len()) == Some(prefix))
}

/// The media list builder, its callee building an attachment's favorite and
/// its animated format test. The last two check the URL's extension: up to
/// build 2383 each loads `gif`, `webp` and `avif` itself (Windows merges them
/// into one literal, Linux keeps them apart), while 2498 checks only `gif`, in
/// one `(url, animated)` helper the favorite builder calls and the test jumps
/// to after picking the URL. The favorite builder clears its `video` flag. The
/// builder calls both and names `.gif`.
///
/// Canary 2.0.101441 (not yet seen on Stable 2.0.101321) splits what used to
/// be one function further: the list builder itself only calls the favorite
/// builder directly; its call to the format test now goes through one more
/// per-item helper it calls once, the same helper the attachment path shares
/// with the embed path's indirect call (see [`embed_animated_check`]). The
/// builder is still the one caller of the favorite builder that loads `.gif`
/// and *reaches* a test, one call deeper than before; see [`reaches`].
fn media_builder<'a>(ix: &'a Index<'a>, gif: &GifLayout) -> Found<(Func<'a>, Func<'a>, usize)> {
    let checks = ix
        .literal(b"gif")
        .filter(|func| loads_prefix(ix, func, b"gif"));
    let starts = checks.iter().map(|func| func.start).collect::<Vec<_>>();
    let mut formats = checks
        .callers()
        .into_iter()
        .chain(checks)
        .collect::<Vec<_>>();
    formats.sort_unstable_by_key(|func| func.start);
    formats.dedup_by_key(|func| func.start);
    let attachment = formats
        .iter()
        .filter(|func| fills_favorite(ix, func, gif))
        .copied()
        .collect::<Vec<_>>();
    let attachment = crate::one("attachment favorite builder", &attachment)?;
    // Callers of a check that merely call it go on to do more than test.
    let tests = formats
        .iter()
        .filter(|func| {
            func.start != attachment.start
                && func.size() < 256
                && (starts.contains(&func.start)
                    || func
                        .steps()
                        .iter()
                        .any(|s| matches!(s.op, Op::Jump(to) if starts.contains(&to))))
        })
        .map(|func| func.start)
        .collect::<Vec<_>>();
    let build = attachment
        .callers()
        .filter(|func| loads_prefix(ix, func, b".gif") && reaches(ix, func, &tests))
        .one("media list builder")?;
    let calls = build.calls();
    // Direct first, exactly as every build before Canary 2.0.101441 needs: only
    // widen to one callee deeper (see `reaches`) when nothing direct qualifies,
    // so a build that already has a unique direct match (Stable 2.0.101321,
    // 0.1.0.2498, 0.1.0.2208) keeps picking it and nothing else.
    let direct = tests
        .iter()
        .copied()
        .filter(|test| calls.contains(test))
        .collect::<Vec<_>>();
    let test = if direct.is_empty() {
        let deeper = calls
            .iter()
            .filter_map(|&callee| ix.function(callee))
            .flat_map(|callee| callee.calls())
            .collect::<Vec<_>>();
        tests
            .into_iter()
            .filter(|test| deeper.contains(test))
            .collect()
    } else {
        direct
    };
    Ok((build, attachment, only(test, "animated format check")?))
}

/// Whether `func` calls one of `targets`, directly or through one callee it calls: Canary
/// 2.0.101441's list builder reaches its format test only through an extra per-item helper (see
/// [`media_builder`]), one call deeper than the direct call every other build so far makes.
fn reaches(ix: &Index<'_>, func: &Func<'_>, targets: &[usize]) -> bool {
    let calls = func.calls();
    calls.iter().any(|c| targets.contains(c))
        || calls
            .iter()
            .filter_map(|&c| ix.function(c))
            .any(|callee| callee.calls().iter().any(|c| targets.contains(c)))
}

/// Whether `func` stores a cleared `video` flag beside a `GifFavorite`'s width
/// and height through one base register. Other bytes at the flag's offset,
/// such as a stack argument, come without those.
fn fills_favorite(ix: &Index<'_>, func: &Func<'_>, gif: &GifLayout) -> bool {
    let steps = func.steps();
    let stores = |at: usize, len: u8, on: Reg| {
        steps.iter().any(|s| {
            matches!(s.op, Op::Store { offset, size, base, .. }
            if base == on && size == len && usize::try_from(offset).ok() == Some(at))
        })
    };
    steps.iter().any(|s| {
        matches!(s.op, Op::Store { offset, size: 1, value, base }
         if usize::try_from(offset).ok() == Some(gif.video)
            && base != ix.isa.sp()
            && ix.isa.is_zero(value)
            && stores(gif.width, 4, base)
            && stores(gif.height, 4, base))
    })
}

/// The builder's one call to its animated format test for an attachment
/// (both URLs and the attachment's animated flag), which decides whether it
/// builds an animation, and the embed path's call to the same test (see
/// [`embed_animated_check`]).
///
/// Stable 2.0.101652 (task 2.4.34, issue #868) and Canary 2.0.101441 make no
/// direct call from the builder any more: the test only checks a URL's
/// extension now, and the builder reaches it through two callees, each with
/// one call to it. One is the per-item helper that picks an item's format
/// (2.0.101652 `0x14dd97132`, 518 bytes, called three times; Canary
/// `0x14dccf835`): it takes the attachment's animated flags, falls back to
/// the test when the URL is not one of the fixed formats and passes its
/// answer on with the item. The other is the media proxy's URL builder
/// (`0x14dd85fd3`, 2819 bytes, nine calls; Canary `0x14dcbe7be`): it writes
/// the proxy query and calls the test only to add `animated=true`, so it is
/// the one of the two that loads the `animated` parameter name. That one
/// serves linked images and other proxied media, the embed path; the item
/// helper's call is the attachment's. Read statically; a hook on either site
/// should be checked live first.
fn animated_checks(ix: &Index<'_>, build: Func<'_>, test: usize) -> Found<(usize, usize)> {
    if !calls_to(&build, test).is_empty() {
        return Ok((
            animated_check(build, test)?,
            embed_animated_check(ix, build, test)?,
        ));
    }
    let mut helpers = build
        .calls()
        .into_iter()
        .filter(|&callee| callee != test && callee != build.start)
        .collect::<Vec<_>>();
    helpers.sort_unstable();
    helpers.dedup();
    let (mut item, mut proxy) = (Vec::new(), Vec::new());
    for func in helpers.into_iter().filter_map(|callee| ix.function(callee)) {
        let [site] = calls_to(&func, test)[..] else {
            continue;
        };
        if loads_prefix(ix, &func, b"animated") {
            proxy.push(site);
        } else {
            item.push(site);
        }
    }
    Ok((
        crate::one(
            "item format helper's call to the animated format check",
            &item,
        )?,
        crate::one(
            "media proxy helper's call to the animated format check",
            &proxy,
        )?,
    ))
}

/// Where `func` calls `target`.
fn calls_to(func: &Func<'_>, target: usize) -> Vec<usize> {
    func.steps()
        .iter()
        .filter(|s| s.op == Op::Call(target))
        .map(|s| s.at)
        .collect()
}

/// The builder's one direct call to its animated format test for an
/// attachment, up to Stable 2.0.101321.
fn animated_check(build: Func<'_>, test: usize) -> Found<usize> {
    crate::one(
        "builder call to the animated format check",
        &calls_to(&build, test),
    )
}

/// The one helper of the builder that runs the animated format test, for
/// embed media such as linked images, and its call to it (builds whose
/// builder calls the test directly).
fn embed_animated_check(ix: &Index<'_>, build: Func<'_>, test: usize) -> Found<usize> {
    let sites = build
        .calls()
        .into_iter()
        .filter(|&callee| callee != test && callee != build.start)
        .filter_map(|callee| ix.function(callee))
        .flat_map(|func| calls_to(&func, test))
        .collect();
    only(sites, "embed calls to the animated format check")
}

/// Room the runtime reserves for a keyed component element.
pub const POSTER_ELEMENT_CAP: usize = 0x200;
/// Room the runtime reserves for a cloned accessory context.
pub const POSTER_CONTEXT_CAP: usize = 0x400;

/// What the runtime needs to put a keyed component, an `Rc<dyn Fn(&mut
/// Window, &mut App) -> AnyElement>`, into an unplayed video's play cover.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct PosterStar {
    /// Where the runtime adds the star to the node the renderer names
    /// `attachment-play-cover`, a call returning that node: the last
    /// `child(cover, node)` where the renderer adds the poster image and play
    /// overlay to the cover after naming it (a star added before them paints
    /// under the image), else the naming call `(node, id, len)` itself.
    pub cover: usize,
    /// `() -> node`, a fresh node.
    pub node_new: usize,
    /// `(out, key, len, rc, vtable, node) -> out`: a keyed component around
    /// the closure in `rc`, holding `node` as its fallback.
    pub component: usize,
    /// `(node, &component) -> node`, moving the component into `node`.
    pub push: usize,
    pub element_size: usize,
    /// The accessory context's `clone(out, &context)` and `drop(&mut
    /// context)`.
    pub context_clone: usize,
    pub context_drop: usize,
    pub context_size: usize,
}

/// [`FavoriteMedia::poster`] with why it is `None`, for `phoecord sigs`.
pub fn poster(ix: &Index<'_>, found: &FavoriteMedia) -> Found<PosterStar> {
    let video = found.video.as_ref().ok_or(NO_VIDEO_STAR)?;
    poster_star(ix, Abi::of(ix.isa)?, found.render, video)
}

/// The backend component path exists even without the optional GIF star.
pub(crate) struct ComponentPath {
    pub push: usize,
    pub keyed: usize,
    pub vtable: usize,
    builder_at: usize,
}

pub(crate) fn backend_component(ix: &Index<'_>) -> Found<ComponentPath> {
    let abi = Abi::of(ix.isa)?;
    let layouts = serialized_layouts(ix).or_else(|_| debug_layouts(ix))?;
    let render = attachment_renderer(ix, layouts.animation)?;
    let body = Body::at(ix, abi, render).ok_or("attachment renderer is unreadable")?;
    component_path(ix, abi, &body, &body.flow(ix))
}

fn component_path(ix: &Index<'_>, abi: Abi, body: &Body, flow: &Flow) -> Found<ComponentPath> {
    let at = video_builder_call(ix, body, flow)?;
    let Some(Val::Frame(out)) = flow.calls[at].int(0) else {
        return Err("video builder has no return slot".to_owned());
    };
    // The node takes the component from the builder's slot next.
    let push = flow
        .calls
        .get(at + 1)
        .filter(|c| c.int(1) == Some(Val::Frame(out)))
        .and_then(|c| c.target)
        .ok_or("video component is not pushed into a node")?;
    let builder_at = flow.calls[at].target.ok_or("video builder is unreadable")?;
    let builder = Body::at(ix, abi, builder_at).ok_or("video builder is unreadable")?;
    let builder_flow = builder.flow(ix);
    // Its last call before returning wraps the closure in a component; the
    // calls after the return unwind.
    let ret = builder
        .code
        .iter()
        .rposition(|i| i.mnemonic() == Mnemonic::Ret)
        .ok_or("video builder never returns")?;
    let wrapper = builder_flow
        .calls
        .iter()
        .rev()
        .find(|c| c.index < ret)
        .and_then(|c| c.target)
        .ok_or("video builder makes no component")?;
    let (keyed, vtable) = keyed_component(ix, abi, wrapper)?;
    Ok(ComponentPath {
        push,
        keyed,
        vtable,
        builder_at,
    })
}

fn poster_star(ix: &Index<'_>, abi: Abi, render: usize, video: &VideoStar) -> Found<PosterStar> {
    let body = Body::at(ix, abi, render).ok_or("attachment renderer is unreadable")?;
    let flow = body.flow(ix);
    let ComponentPath {
        push,
        keyed,
        vtable,
        builder_at,
    } = component_path(ix, abi, &body, &flow)?;
    let builder = Body::at(ix, abi, builder_at).ok_or("video builder is unreadable")?;
    let builder_flow = builder.flow(ix);
    let (context_clone, context_size) =
        context_clone(&builder_flow).map_err(|err| format!("{err} ({builder_at:#x})"))?;
    if context_size > POSTER_CONTEXT_CAP {
        return Err(format!("accessory context is {context_size:#x} bytes"));
    }
    let shared = ix
        .function(keyed)
        .and_then(|f| f.calls().first().copied())
        .ok_or("keyed component constructor makes no calls")?;
    Ok(PosterStar {
        cover: play_cover(ix, abi, &body, &flow, shared)?,
        node_new: node_new(ix, render)?,
        component: node_component(ix, abi, keyed)?,
        push,
        element_size: element_size(ix, push)?,
        context_clone,
        context_drop: context_drop(ix, vtable, video.context)?,
        context_size,
    })
}

/// `cmp kind, 4; sete al; or al, playing; je cover`: the renderer builds the
/// video component for a clip or a playing video and otherwise draws the
/// poster under a play cover. The fall-through calls the component's builder,
/// the one helper that names it `media-{}-{}`. Returns that call's index in
/// `flow.calls`.
fn video_builder_call(ix: &Index<'_>, body: &Body, flow: &Flow) -> Found<usize> {
    let creators = ix
        .literal(b"media-{}-{}")
        .into_iter()
        .map(|f| f.start)
        .collect::<Vec<_>>();
    let code = &body.code;
    let found = code
        .windows(4)
        .enumerate()
        .filter(|(_, w)| {
            let ors_al = (w[2].op0_register() == Register::AL
                && w[2].op1_kind() == OpKind::Register)
                || (w[2].op1_kind() == OpKind::Register
                    && w[2].op1_register() == Register::AL
                    && w[2].op0_kind() == OpKind::Register);
            w[0].mnemonic() == Mnemonic::Cmp
                && w[0].op1_kind() == OpKind::Immediate8
                && w[0].immediate8() == 4
                && w[1].mnemonic() == Mnemonic::Sete
                && w[1].op0_register() == Register::AL
                && w[2].mnemonic() == Mnemonic::Or
                && ors_al
                && w[2].op0_register() != w[2].op1_register()
                && (w[0].op0_kind() != OpKind::Register
                    || ![w[2].op0_register(), w[2].op1_register()].contains(&w[0].op0_register()))
                && w[3].mnemonic() == Mnemonic::Je
        })
        .filter_map(|(at, _)| {
            let end = code[at + 4..]
                .iter()
                .take(80)
                .position(|i| matches!(i.mnemonic(), Mnemonic::Ret | Mnemonic::Jmp))
                .map_or(at + 84, |n| at + 4 + n);
            flow.calls.iter().position(|c| {
                c.index > at + 3
                    && c.index < end.min(code.len())
                    && c.target.is_some_and(|t| creators.contains(&t))
            })
        })
        .collect();
    only(found, "video builder calls")
}

/// Where the renderer's cover gets its last child, see [`cover`]. 2.0.100825
/// builds the cover in a helper the renderer calls, which loads the id.
fn play_cover(ix: &Index<'_>, abi: Abi, body: &Body, flow: &Flow, shared: usize) -> Found<usize> {
    let inline = cover_id(ix, abi, flow, shared).and_then(|id| cover(body, flow, id));
    if inline.is_ok() {
        return inline;
    }
    let called = flow
        .calls
        .iter()
        .filter_map(|c| c.target)
        .collect::<Vec<_>>();
    let mut helpers = ix
        .text(PLAY_COVER)
        .into_iter()
        .flat_map(|at| ix.loads_of(at..at + 1))
        .filter_map(|(site, _)| ix.function(site).map(|func| func.start))
        .filter(|start| called.contains(start))
        .collect::<Vec<_>>();
    helpers.sort_unstable();
    helpers.dedup();
    let sites = helpers
        .into_iter()
        .filter_map(|helper| {
            let body = Body::at(ix, abi, helper)?;
            let flow = body.flow(ix);
            cover(&body, &flow, cover_id(ix, abi, &flow, shared).ok()?).ok()
        })
        .collect::<Vec<_>>();
    if sites.is_empty() {
        return inline;
    }
    only(sites, "play cover helpers")
}

const PLAY_COVER: &[u8] = b"attachment-play-cover";

/// The renderer's call naming its cover: `(node, "attachment-play-cover",
/// len)`, through a helper that first makes the id a `SharedString` with
/// `shared`. The cover's children name it too, as the group whose hover they
/// follow, through helpers that take more arguments. Returns the call's index
/// in `flow.calls`.
fn cover_id(ix: &Index<'_>, abi: Abi, flow: &Flow, shared: usize) -> Found<usize> {
    const ID: &[u8] = PLAY_COVER;
    let more = abi.reg(3);
    let sites = flow
        .calls
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            matches!(c.int(1), Some(Val::Addr(at))
            if usize::try_from(at).is_ok_and(|at| ix.image.read(at, ID.len()) == Some(ID)))
                && c.int(2) == Some(Val::Imm(ID.len() as u64))
        })
        .filter_map(|(at, c)| {
            let callee = ix.function(c.target?)?;
            let head = decode(ix, callee)?;
            let head = &head[..head.iter().position(flow::is_call)?];
            let three = !head.iter().any(|i| {
                (0..i.op_count()).any(|n| {
                    i.op_kind(n) == OpKind::Register && i.op_register(n).full_register() == more
                })
            });
            let makes_id = callee.calls().iter().position(|&call| call == shared);
            three.then_some((at, makes_id?))
        })
        .collect::<Vec<_>>();
    // 2.0.100825 looks the node up before making the id, where the group's
    // helpers make it first.
    let first = sites
        .iter()
        .filter(|&&(_, made)| made == 0)
        .map(|&(at, _)| at)
        .collect();
    let second = sites
        .iter()
        .filter(|&&(_, made)| made == 1)
        .map(|&(at, _)| at)
        .collect();
    only(first, "play cover ids").or_else(|err| only(second, "play cover ids").map_err(|_| err))
}

/// The cover's last `child(cover, node)`: of the calls on the cover's handle
/// after its id that take another node, those to the callee made more than
/// once, the image's and the overlay's, else the last of them. Without such
/// calls, the id's.
fn cover(body: &Body, flow: &Flow, id: usize) -> Found<usize> {
    let Some(cover @ Val::Ret(_)) = flow.calls[id].int(0) else {
        return Err("play cover is not a node handle".to_owned());
    };
    let adds = flow.calls[id + 1..]
        .iter()
        .filter(|c| c.int(0) == Some(cover) && matches!(c.int(1), Some(Val::Ret(_))))
        .filter(|c| c.int(1) != Some(cover))
        .collect::<Vec<_>>();
    let mut targets = adds.iter().filter_map(|c| c.target).collect::<Vec<_>>();
    targets.sort_unstable();
    let repeated = targets
        .chunk_by(|a, b| a == b)
        .filter(|calls| calls.len() >= 2)
        .map(|calls| calls[0])
        .collect::<Vec<_>>();
    let child = match (&repeated[..], &adds[..]) {
        ([], []) => return at_usize(body.code[flow.calls[id].index].ip()),
        // 2.0.100825 adds the image from its source through another call, and
        // only the overlay as a node.
        ([], [.., last]) => return at_usize(body.code[last.index].ip()),
        (&[child], _) => child,
        (..) => return Err(format!("{} play cover child adders", repeated.len())),
    };
    let last = adds
        .iter()
        .rev()
        .find(|c| c.target == Some(child))
        .ok_or("play cover gets no children")?;
    at_usize(body.code[last.index].ip())
}

/// Discord's node constructor, which the renderer calls at least twice with
/// no arguments.
fn node_new(ix: &Index<'_>, render: usize) -> Found<usize> {
    let this = ix.isa.arg(0).ok_or("no first argument register")?;
    let steps = ix
        .function(render)
        .ok_or("attachment renderer is not a function")?
        .steps();
    let calls = steps
        .iter()
        .enumerate()
        .filter_map(|(at, s)| match s.op {
            Op::Call(callee) => Some((at, callee)),
            _ => None,
        })
        .collect::<Vec<_>>();
    // Pointer helpers share the shape but take their pointer first.
    let sets_first = |at: usize| {
        steps[at.saturating_sub(3)..at]
            .iter()
            .any(|s| s.writes & 1 << this != 0)
    };
    let mut targets = calls
        .iter()
        .map(|&(_, callee)| callee)
        .filter(|&callee| {
            calls
                .iter()
                .filter(|&&(_, other)| other == callee)
                .all(|&(at, _)| !sets_first(at))
        })
        .collect::<Vec<_>>();
    targets.sort_unstable();
    let found = targets
        .chunk_by(|a, b| a == b)
        .filter(|calls| calls.len() >= 2)
        .map(|calls| calls[0])
        .filter(|&callee| pooled(ix, callee))
        .collect::<Vec<_>>();
    crate::one("node constructor", &found)
}

/// Whether `func`, past leading jumps (build 2383 chains two thunks), takes
/// nothing and first tries its pool, `call; test rax, rax`. macOS keeps frame
/// pointers, so its thunks push and pop `rbp` around the jump.
pub(crate) fn pooled(ix: &Index<'_>, mut func: usize) -> bool {
    const THUNKS: usize = 4;
    for _ in 0..THUNKS {
        let Ok(head) = ix.func(func).map(|f| f.head(4)) else {
            break;
        };
        let Some((jump, target)) = head.iter().enumerate().find_map(|(at, s)| match s.op {
            Op::Jump(target) => Some((at, target)),
            _ => None,
        }) else {
            break;
        };
        let frame = head[..jump].iter().all(|s| {
            matches!(s.native, Native::X86(Mnemonic::Push | Mnemonic::Pop))
                || matches!(s.op, Op::Move { src, .. } if src == ix.isa.sp())
        });
        if !frame {
            break;
        }
        func = target;
    }
    let Ok(head) = ix.func(func).map(|f| f.head(24)) else {
        return false;
    };
    header::takes_nothing(ix, func)
        && head
            .iter()
            .position(|s| matches!(s.op, Op::Call(_)))
            .and_then(|call| head.get(call + 1))
            .is_some_and(|s| matches!(s.native, Native::X86(Mnemonic::Test)))
}

/// The builder's first call cloning one of its arguments into a frame slot,
/// `clone(&mut slot, arg)`, whose slot it later copies whole with `rep
/// movsb`. Build 2383 passes the context on the stack, takes it as an
/// `Option<&Context>` (null for the no-accessory tag) and clones that, so its
/// clone writes the tag for null and otherwise clones the context the same
/// way.
fn context_clone(flow: &Flow) -> Found<(usize, usize)> {
    flow.calls
        .iter()
        .find_map(|call| {
            let (Some(Val::Frame(slot)), Some(Val::Arg(_) | Val::Ret(_))) =
                (call.int(0), call.int(1))
            else {
                return None;
            };
            let size = flow
                .copies
                .iter()
                .find_map(|copy| match (copy.src, copy.len) {
                    (Some(Val::Frame(from)), Some(Val::Imm(len)))
                        if from == slot && copy.index > call.index =>
                    {
                        usize::try_from(len).ok()
                    }
                    _ => None,
                })?;
            Some((call.target?, size))
        })
        .ok_or_else(|| "video builder does not clone its accessory context".to_owned())
}

/// The video's component wrapper calls the keyed component constructor with
/// its closure vtable as the fifth argument. Returns `(constructor,
/// vtable)`.
fn keyed_component(ix: &Index<'_>, abi: Abi, wrapper: usize) -> Found<(usize, usize)> {
    const VTABLE: usize = 4;
    let body = Body::at(ix, abi, wrapper).ok_or("video component wrapper is unreadable")?;
    body.flow(ix)
        .calls
        .iter()
        .find_map(|c| match c.int(VTABLE) {
            Some(Val::Addr(vtable)) => Some((c.target?, usize::try_from(vtable).ok()?)),
            _ => None,
        })
        .ok_or_else(|| "video component wrapper passes no closure vtable".to_owned())
}

/// The functions `func` calls before its last return. Linux builds put
/// unwind cleanup after it, Windows builds in separate funclets.
pub(crate) fn returning_calls(func: Func<'_>) -> Vec<usize> {
    let end = func
        .steps()
        .iter()
        .rev()
        .find(|s| s.op == Op::Ret)
        .map_or(func.end, |s| s.at);
    func.calls_at()
        .into_iter()
        .filter(|&(site, _)| site < end)
        .map(|(_, callee)| callee)
        .collect()
}

/// The keyed constructor's sibling that takes its key as a `&str` like it but
/// boxes a node as its fallback: it calls the same key and element helpers
/// and one more, which allocates the node's 8 bytes. Linux builds keep
/// several byte-for-byte equivalent copies of it where Windows folds them,
/// so the copy nearest the keyed constructor, from the same codegen unit,
/// stands for them all.
pub(crate) fn node_component(ix: &Index<'_>, abi: Abi, keyed: usize) -> Found<usize> {
    let calls = returning_calls(
        ix.function(keyed)
            .ok_or("keyed component constructor is not a function")?,
    );
    let (Some(&key), Some(&element)) = (calls.first(), calls.last()) else {
        return Err("keyed component constructor makes no calls".to_owned());
    };
    let boxes_node = |boxer: usize| {
        Body::at(ix, abi, boxer).is_some_and(|body| {
            body.flow(ix)
                .calls
                .iter()
                .any(|c| c.int(0) == Some(Val::Imm(8)))
        })
    };
    let mut found = ix
        .call_sites(element)
        .into_iter()
        .filter_map(|site| ix.function(site))
        .filter(|f| f.start != keyed)
        .filter(|f| {
            let mut calls = returning_calls(*f);
            calls.sort_unstable();
            calls.dedup();
            calls.len() == 3
                && calls.contains(&key)
                && calls.contains(&element)
                && calls
                    .iter()
                    .find(|&&c| c != key && c != element)
                    .is_some_and(|&boxer| boxes_node(boxer))
        })
        .map(|f| f.start)
        .collect::<Vec<_>>();
    found.sort_unstable();
    found.dedup();
    found
        .into_iter()
        .min_by_key(|&start| start.abs_diff(keyed))
        .ok_or_else(|| "node component constructors matched 0 times".to_owned())
}

/// The closure's drop releases the component's accessory context with
/// `drop(&mut self.context)`.
fn context_drop(ix: &Index<'_>, vtable: usize, context: usize) -> Found<usize> {
    const RBP: Reg = 5;
    let this = ix.isa.arg(0).ok_or("no first argument register")?;
    let drop = ix
        .image
        .read_usize(vtable)
        .and_then(|drop| ix.function(drop))
        .ok_or("video closure drop is unreadable")?;
    let found = drop
        .steps()
        .windows(2)
        .filter_map(|w| match (w[0].op, w[1].op) {
            (Op::Offset { reg, base, offset }, Op::Call(callee))
                if reg == this
                    && base != ix.isa.sp()
                    && base != RBP
                    && usize::try_from(offset).ok() == Some(context) =>
            {
                Some(callee)
            }
            _ => None,
        })
        .collect();
    only(found, "accessory context drops")
}

/// The push boxes the component by copying it whole with `rep movsb` in its
/// first callee.
pub(crate) fn element_size(ix: &Index<'_>, push: usize) -> Found<usize> {
    let steps = ix
        .function(push)
        .and_then(|f| ix.function(*f.calls().first()?))
        .ok_or("component push makes no calls")?
        .steps();
    locate::copies(ix, &steps, &locate::regs_of(ix, &steps))
        .first()
        .map(|copy| copy.len)
        .filter(|&size| (0x20..=POSTER_ELEMENT_CAP).contains(&size))
        .ok_or_else(|| "component element size is unknown".to_owned())
}

/// The one callee of `attachment` called exactly twice by it and its callees,
/// making the favorite's two Strings: both from `attachment` up to build
/// 2383, the source through a media proxy helper that falls back to the
/// constructor on 2498. Linux and macOS builds put unwind cleanup after the
/// return, so only calls before it count.
///
/// The constructor takes `(out, ptr, len)` in registers. Stable 2.0.101652
/// (task 2.4.34) inlines it into the favorite builder, whose one remaining
/// twice-called callee is the allocation it starts with
/// (`RawVec::try_allocate_in`, five arguments): a callee reading a fourth
/// argument is not the constructor, and with none left the build has no
/// constructor to call (`None`).
fn string_constructor(ix: &Index<'_>, abi: Abi, attachment: Func<'_>) -> Found<Option<usize>> {
    let direct = returning_calls(attachment);
    let calls = direct
        .iter()
        .filter_map(|&callee| ix.function(callee))
        .flat_map(returning_calls)
        .chain(direct.iter().copied())
        .collect::<Vec<_>>();
    let twice = direct
        .iter()
        .copied()
        .filter(|callee| calls.iter().filter(|other| *other == callee).count() == 2)
        // Canary 2.0.101441: `attachment` also calls the media proxy helper's
        // own proxy attempt directly (not only its constructor fallback),
        // so that bigger function ties the constructor's count of two; a
        // thin String constructor is never as large as that proxy logic.
        .filter(|&callee| ix.function(callee).is_some_and(|f| f.size() <= 512))
        .filter(|&callee| {
            ix.function(callee)
                .and_then(|f| decode(ix, f))
                .is_some_and(|code| !reads_arg(&code, abi.reg(3)))
        })
        .collect::<Vec<_>>();
    if twice.is_empty() {
        return Ok(None);
    }
    only(twice, "twice-called String constructor").map(Some)
}

/// Whether `code` reads the argument register `arg` before it writes it, in
/// its order in the image.
fn reads_arg(code: &[Instruction], arg: Register) -> bool {
    for insn in code {
        let uses = |reg: Register| reg != Register::None && reg.full_register() == arg;
        let read = (0..insn.op_count()).any(|op| match insn.op_kind(op) {
            OpKind::Register => uses(insn.op_register(op)) && (op > 0 || !writes_only(insn)),
            OpKind::Memory => uses(insn.memory_base()) || uses(insn.memory_index()),
            _ => false,
        });
        if read {
            return true;
        }
        if insn.op0_kind() == OpKind::Register && uses(insn.op0_register()) {
            return false;
        }
    }
    false
}

/// Whether `insn` only writes its first operand (`xor reg, reg` included).
fn writes_only(insn: &Instruction) -> bool {
    match insn.mnemonic() {
        Mnemonic::Mov | Mnemonic::Movzx | Mnemonic::Movsx | Mnemonic::Movsxd | Mnemonic::Lea => {
            true
        }
        Mnemonic::Xor | Mnemonic::Sub => {
            insn.op1_kind() == OpKind::Register && insn.op1_register() == insn.op0_register()
        }
        _ => false,
    }
}

/// The media `Vec`'s stride: an `imul reg, reg, size` in a small callee of the
/// builder that also loads `size` as an argument (its `Vec::push`).
///
/// Stable 2.0.101652 (task 2.4.34) inlines that push into a larger callee
/// (`0x14abaacbb`, 2423 bytes: grow when full, `imul rcx, len, 0x2d8`, then a
/// `memcpy` of `0x2d8` bytes): when no small callee has the shape, any callee
/// of the builder with it is taken.
fn item_stride(ix: &Index<'_>, abi: Abi, build: Func<'_>) -> Found<usize> {
    let small = strides(ix, abi, build, Some(160));
    if !small.is_empty() {
        return only(small, "media vector strides");
    }
    only(strides(ix, abi, build, None), "media vector strides")
}

/// The strides [`item_stride`] reads in the builder's callees of up to `max`
/// bytes (any size for `None`).
fn strides(ix: &Index<'_>, abi: Abi, build: Func<'_>, max: Option<usize>) -> Vec<usize> {
    let args = abi
        .regs()
        .iter()
        .filter_map(|reg| u8::try_from(reg.number()).ok())
        .collect::<Vec<_>>();
    let mut sizes = Vec::new();
    for func in build
        .calls()
        .into_iter()
        .filter_map(|callee| ix.function(callee))
    {
        if max.is_some_and(|max| func.size() > max) {
            continue;
        }
        let steps = func.steps();
        for insn in decode(ix, func).into_iter().flatten() {
            if insn.mnemonic() != Mnemonic::Imul
                || !matches!(
                    insn.op2_kind(),
                    OpKind::Immediate32 | OpKind::Immediate32to64
                )
            {
                continue;
            }
            let size = insn.immediate32();
            if size > 128
                && steps.iter().any(|s| {
                    matches!(s.op, Op::Imm { reg, value } if value == u64::from(size) && args.contains(&reg))
                })
            {
                sizes.push(size as usize);
            }
        }
    }
    sizes
}

#[cfg(test)]
mod tests {
    use super::{GifLayout, validate_ranges};

    #[test]
    fn media_fields_cannot_overlap_or_leave_the_allocation() {
        assert!(validate_ranges(32, &mut [(24, 8), (0, 24)]).is_ok());
        assert!(validate_ranges(32, &mut [(0, 24), (16, 8)]).is_err());
        assert!(validate_ranges(32, &mut [(24, 9)]).is_err());
        assert!(validate_ranges(usize::MAX, &mut [(usize::MAX - 3, 8)]).is_err());
    }

    #[test]
    fn gif_favorite_size_covers_its_last_field() {
        assert_eq!(GifLayout::new([0, 24, 48, 52, 56], None).unwrap().size, 64);
        assert!(GifLayout::new([0, 16, 48, 52, 56], None).is_err());
        // 2.0.101321: `gif_src` between the URLs and the size.
        assert_eq!(
            GifLayout::new([0, 0x18, 0x48, 0x4c, 0x50], Some(0x30))
                .unwrap()
                .size,
            0x58
        );
        assert!(GifLayout::new([0, 0x18, 0x48, 0x4c, 0x50], Some(0x40)).is_err());
    }
}

#[cfg(all(test, desktop_locators))]
mod dyn_call_tests {
    use super::dyn_calls;
    use crate::{
        image::Format,
        index::{Index, Isa, test_image},
    };

    /// The vtable slots `code` calls through, read as a Linux build's function.
    fn slots(code: &[u8]) -> Vec<i64> {
        let mut image = test_image::image(Format::Elf, code.to_vec());
        let base = test_image::BASE;
        let eh = base + 0x1000;
        image.segments.push(crate::image::Segment {
            addr: eh,
            bytes: crate::image::test_eh_frame(eh, &[(base, base + code.len(), None)]).into(),
            executable: false,
            writable: false,
        });
        image.eh_frame_hdr = Some(eh);
        let ix = Index::new(&image, Isa::X86_64 { win64: false });
        let func = ix.func(base).unwrap();
        dyn_calls(&ix, &func)
            .into_iter()
            .map(|(_, slot)| slot)
            .collect()
    }

    #[test]
    fn a_linux_method_is_called_in_place_or_through_a_register() {
        // call [r13+0x38]; mov r10, [r13+0x70]; mov rcx, rbp; push rax; call r10; ret
        let code = [
            0x41, 0xFF, 0x55, 0x38, 0x4D, 0x8B, 0x55, 0x70, 0x48, 0x89, 0xE9, 0x50, 0x41, 0xFF,
            0xD2, 0xC3,
        ];
        assert_eq!(slots(&code), [0x38, 0x70]);
    }

    #[test]
    fn a_linux_vtable_may_sit_in_rbp_unless_it_is_the_frame_pointer() {
        // mov r10, [rbp+0x70]; call r10; call [rbp+0x38]; ret
        let body = [
            0x4C, 0x8B, 0x55, 0x70, 0x41, 0xFF, 0xD2, 0xFF, 0x55, 0x38, 0xC3,
        ];
        assert_eq!(slots(&body), [0x70, 0x38]);
        // push rbp; mov rbp, rsp; the same
        let framed = [&[0x55, 0x48, 0x89, 0xE5][..], &body].concat();
        assert!(slots(&framed).is_empty());
    }

    #[test]
    fn a_register_written_since_the_load_is_no_slot() {
        // mov r10, [r13+0x70]; mov r10, rcx; call r10; ret
        let code = [
            0x4D, 0x8B, 0x55, 0x70, 0x49, 0x89, 0xCA, 0x41, 0xFF, 0xD2, 0xC3,
        ];
        assert!(slots(&code).is_empty());
        // mov r10, [r13+0x70]; call $+5, which may clobber r10; call r10; ret
        let code = [
            0x4D, 0x8B, 0x55, 0x70, 0xE8, 0x00, 0x00, 0x00, 0x00, 0x41, 0xFF, 0xD2, 0xC3,
        ];
        assert!(slots(&code).is_empty());
    }
}
