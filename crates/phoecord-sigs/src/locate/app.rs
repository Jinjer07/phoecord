//! The root view's render, `DiscordApp::render`, found by what it draws.
//!
//! The view-type route ([`super::views::view_render`]) finds a view's render from the closure
//! that renders its entity. On arm64 that route does not reach `DiscordApp` (its render closure
//! is loaded by a function that does not name the type), so the root view is found by its own
//! contents: the one large function that gives the "Try Again" button of the connection error
//! the id `main-app-retry`, and whose one caller is a view's wrapper: the closure that borrows
//! the entity, calls the render and hands its element to `Div::into_any_element`. Up to macOS
//! Canary 2.0.102237 the render also called the function drawing the "Build expired" banner
//! itself; 2.0.102242 draws that banner behind a component, so it is no sign of the render.
//! The root view is the one thing the PhoeCord overlay (toasts) and the theme's background
//! picture draw on.

use crate::{
    Found,
    index::{Func, Index, Isa},
    locate::views::wrapped_render,
};

/// A render is longer than this; the helpers around it are not.
const RENDER_MIN: usize = 0x400;

/// `DiscordApp::render`'s entry, an RVA once the caller adds the image base, given
/// `Div::into_any_element` (`into_any`) from the GPUI builders.
///
/// It is the only function that loads `main-app-retry`, and the view wrapper that is its one
/// caller turns what it returns into an element.
pub fn app_render(ix: &Index<'_>, into_any: usize) -> Found<usize> {
    let mut found = Vec::new();
    for loader in ix.literal(b"main-app-retry").iter() {
        let Some(render) = up_to_render(ix, loader) else {
            continue;
        };
        let render = &render;
        let callers = render.callers();
        let mut callers = callers.iter();
        let (Some(wrapper), None) = (callers.next(), callers.next()) else {
            continue;
        };
        if wraps(ix, wrapper, render, into_any) {
            found.push(render.start);
        }
    }
    crate::only(
        found,
        "DiscordApp render (main-app-retry in a view's wrapper)",
    )
}

/// The render around the function `loader` that loads the id: `loader` itself, or on arm64 the
/// first function at least [`RENDER_MIN`] long up its chain of single callers. macOS Canary
/// 2.0.102295 builds the "Try Again" button in a helper of its own, three calls below the render.
fn up_to_render<'ix>(ix: &'ix Index<'_>, loader: &Func<'ix>) -> Option<Func<'ix>> {
    const DEPTH: usize = 3;
    let mut func = *loader;
    for _ in 0..=DEPTH {
        if func.size() >= RENDER_MIN {
            return Some(func);
        }
        if ix.isa != Isa::Aarch64 {
            return None;
        }
        let callers = func.callers();
        let mut callers = callers.iter();
        let (Some(caller), None) = (callers.next(), callers.next()) else {
            return None;
        };
        func = *caller;
    }
    None
}

/// Whether `wrapper` calls `render` as a view's wrapper does.
fn wraps(ix: &Index<'_>, wrapper: &Func<'_>, render: &Func<'_>, into_any: usize) -> bool {
    // A return through a slot: `x8` and the element in `x0` on arm64.
    ix.isa
        .slot()
        .zip(ix.isa.slot_arg(0))
        .and_then(|regs| wrapped_render(ix, wrapper, into_any, regs, RENDER_MIN))
        == Some(render.start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::test_image;

    /// A wrapper that calls `render` with its return slot in `x8`, then turns what it
    /// returned into an element, is a view's; one that drops it is not.
    #[test]
    fn a_views_wrapper_takes_the_render_through_x8() {
        // Functions of 0x800, 0x8 (`into_any`) and the wrapper, in that order.
        const RENDER: usize = 0;
        const INTO_ANY: usize = 0x200;
        const WRAPPER: usize = 0x204;
        let found = |element_from: u32| {
            let bl = |at: usize, to: usize| {
                0x9400_0000 | (((to as i64 - at as i64) as u32) & 0x03FF_FFFF)
            };
            let mut words = vec![0xD503_201F_u32; WRAPPER]; // nop
            words[INTO_ANY - 1] = 0xD65F_03C0; // ret
            words[INTO_ANY] = 0xD65F_03C0;
            words.extend([
                0x9101_43E8, // add x8, sp, #0x50
                bl(WRAPPER + 1, RENDER),
                0x9100_23E8, // add x8, sp, #8
                element_from,
                bl(WRAPPER + 4, INTO_ANY),
                0xD65F_03C0,
            ]);
            test_image::arm64_functions(&words, &[RENDER, INTO_ANY, WRAPPER], |ix| {
                let render = ix.func(test_image::BASE + 4 * RENDER)?;
                let wrapper = ix.func(test_image::BASE + 4 * WRAPPER)?;
                let into_any = test_image::BASE + 4 * INTO_ANY;
                Ok::<_, String>(wraps(ix, &wrapper, &render, into_any))
            })
        };
        assert_eq!(found(0x9101_43E0), Ok(true)); // add x0, sp, #0x50
        assert_eq!(found(0x9100_23E0), Ok(false)); // add x0, sp, #8
    }
}
