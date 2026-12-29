# The Kiln website

[kilnfilm.pages.dev](https://kilnfilm.pages.dev): films, a guide from an idea to an MP4, a page for connecting agents and a
comparison with Blender. Every page has a markdown twin for AI agents. Plain HTML, one stylesheet, two small scripts, no framework.

## Build

Node 22 or newer. There is nothing to install.

```sh
cd site
xargs -P 8 -I{} curl -sf --create-dirs -o "static/m/{}" "https://kilnfilm.pages.dev/m/{}" < media.txt   # films and pictures, once
node build.js && cp -R static/. dist/
```

`dist/` is the whole site. To look at it: `python3 -m http.server -d dist 8000`.

## Publish

The site is a Cloudflare Pages project.

```sh
npx wrangler@4 pages deploy dist --project-name kilnfilm --branch main
```

## Where things are

| | |
|---|---|
| `build.js` | writes the pages, their markdown twins, `llms.txt`, the sitemap, the data for search engines, the plugin for Claude Code and the lists by which agents find the skills |
| `src/` | the text of the pages, the stylesheet and the scripts. `llms.txt`, `skill.md` and `plugin.md` are for agents. `shot1.kiln`, `parts.sh`, `shot2.sh` and `edit.kiln` are the example that the guide, the skill and `llms.txt` share |
| `static/brand/` | the logo: `kiln-logo-clay.png` for profile pictures, `kiln-mark.svg` and `kiln-wordmark.svg` for everything else, flat versions in black and white |
| `logo/make.js` | draws the logo from circles and straight lines and writes every file that holds it |
| `scenes/` | the Kiln scenes of the clay logo and of the vase: `kiln render scenes/mark.kiln -o mark.png`. `lantern.js` writes the scene of the paper lantern on the front page, `places.js` the places where it hangs |
| `fonts/` | Special Gothic and Martian Mono, [SIL Open Font License](fonts/OFL.txt) |
| `media.txt` | the list of films and pictures. They are too big for this repository |

`build.js` also writes `llms.txt`, `skills/kiln-video/SKILL.md` and `.claude-plugin/marketplace.json` in the root of the repository.
Change their text in `src/`, then build.

## The light on the front page

The browser does not work out the light around the lantern, Kiln did. It rendered the clay word at night with the lantern at 25
places (16 for phones), and once by day. Light adds up, so the page mixes the pictures of the places nearest to the lantern, and
every shadow in the mix is one that Kiln traced. `gates()` in `src/main.js` does this with WebGL 2. Without WebGL, with
"reduce motion" or without scripts, the same picture stands still. The gates belong to the Tokyo film. Their scene is not in this
repository.

## Numbers

Every number on the pages was measured. Speed and tokens come from [docs/RESULTS.md](../docs/RESULTS.md), times of the guide from a Mac
mini (M6). A number that nobody measured does not go on a page.
