-- The cases of the `neovim-mode` conformance test, and what Neovim itself
-- does with each. Writes `neovim.json` beside this file:
--
--   nvim --headless --clean -S apps/flash/tests/data/neovim.lua
--
-- Neovim 0.13 or later (multicursors), with `MINI_NVIM` a checkout of
-- mini.nvim: the keymap's objects and surround keys are its. Keys are in
-- Flash's macro notation.

local o = vim.o
o.ignorecase, o.smartcase = true, true
o.expandtab, o.shiftwidth, o.tabstop, o.softtabstop = true, 4, 4, 4
o.smartindent, o.autoindent, o.shiftround = true, true, true
o.virtualedit = "block"
o.swapfile, o.shadafile, o.clipboard = false, "NONE", ""
o.report = 9999

-- The keymap's own additions to Neovim's.
local map = vim.keymap.set
map({ "n", "x", "o" }, "gH", "0")
map({ "n", "x", "o" }, "H", "^")
map({ "n", "x", "o" }, "L", "$")
map("x", "<", "<gv")
map("x", ">", ">gv")
map("x", "J", ":m '>+1<cr>gv", { silent = true })
map("x", "K", ":m '<-2<cr>gv", { silent = true })
map("x", "p", "P")
map("i", "<C-c>", "<Esc>")
map("i", "<C-a>", "<Home>")
map("i", "<C-e>", "<End>")
map("i", "<C-f>", "<Right>")
map("i", "<C-b>", "<Left>")
map("i", "<C-n>", "<Down>")
map("i", "<C-p>", "<Up>")

do
  vim.opt.rtp:append(assert(vim.env.MINI_NVIM, "MINI_NVIM is not set"))
  require("mini.ai").setup({ n_lines = 500, silent = true })
  require("mini.surround").setup({
    mappings = {
      add = "ys", delete = "ds", replace = "cs", find = "", find_left = "",
      highlight = "", suffix_last = "", suffix_next = "",
    },
    search_method = "cover_or_next",
    silent = true,
  })
  vim.keymap.del("x", "ys")
  map("x", "S", ":<C-u>lua MiniSurround.add('visual')<CR>", { silent = true })
  map("n", "yss", "ys_", { remap = true })
end

-- The Neovim below that reads typed keys stops here.
if vim.g.setup_only then
  return
end

local WORDS = "foo bar.baz, qux\n    second line here\n\nlast  one two\nend\n"
local CODE = "fn main(a, b) {\n    let x = [1, 2, 3];\n    if (x > 0) {\n        call(\"one two\", 'c');\n    }\n}\n\nfn two() {}\n"
local LIST = "one\ntwo\nthree\nfour\nfive\nsix\n"
local NUM = "a 7 b 10\nx-3 0x1f\nid007 z\n99\nnone\n5\n"
local PROSE = "One two. Three four?\nFive six!  Seven.\n\nEight nine. Ten.\n  indented text.\n\n\nEnd here.\n"
local FOO = "foo bar foo\nbaz foo bar\nfoo end\n"
local WIDE = "ab\n\nabcdef\nabcdefghij\nxyz\n"
local UNI = "héllo wörld ünï\nabc éé def\n"

local cases = {}
local function add(text, list)
  for _, keys in ipairs(list) do
    cases[#cases + 1] = { text = text, keys = keys }
  end
end

-- Motions
add(WORDS, {
  "Gj", "G$j", "Gjx", "jGjk", "vGj", "VGjd", "G3j", "Gl", "Gk", "kx", "lk", "jwk", "GA!<esc>jx", "wvlIX<esc>", "wvlAX<esc>", "wvjhAX<esc>",
  "w", "ww", "www", "5w", "w2w", "jw", "jww", "jjw", "20w", "W", "WW", "WWW", "e", "ee", "eee", "4e",
  "E", "EE", "jje", "$b", "$bb", "$B", "G3b", "Gge", "Ggege", "jjjgE", "jjj$ge", "$", "2$", "j$", "j$k",
  "j^", "j0", "j$H", "jL", "jgH", "jg_", "l", "3l", "99l", "$h", "$3h", "j", "2j", "99j", "G", "Gk", "3G",
  "Ggg", "3gg", "$j", "$jj", "$jjj", "$jjjk", "jlljj", "jlljjj", "jlljjk", "fb", "2fb", "fz", "tb", "tb;",
  "fo;", "fo;;", "fo;,", "$Fo", "$To", "$To;", "$Fo;,", "fa;", "ta;;", "+", "2+", "3_", "G_", "5|", "j5|",
  "j<backspace>", "}", "}}", "G{", "jjj{", "go", "8go",
  "gg$w", "j$w", "jjjw", "jjj3w", "Gw", "G$w", "3e", "j^ge", "wge", "$%", "M",
})
add(PROSE, {
  ")", "))", ")))", "))))", ")))))", "))))))", "G(", "G((", "G(((", "G((((", "j(", "$(", "j)", "2)", "}", "}}", "}}}", "G{", "G{{", "jjj{",
  "d)", ")d)", "d(", "$d(", "dis", "das", ")dis", ")das", "jdis", "jdas", "j$dis", "j$das", "2das", "vis", "visis", "vas", "vasas", "cisX<esc>",
  "dip", "dap", "jjdip", "jjdap", "jjjdap", "jjjdip", "jjjjjdip", "jjjjjdap", "Gdap", "Gdip", "2dap", "yipP", "vip", "vipip", "vap", "vapap", "vipd", "d}", "d{", "jjjd}", "jjjjd{", "y}P", "c}X<esc>",
})
add(CODE, {
  "%", "f(%", "f(%%", "f{%", "j%", "j%%", "jj%", "5j%", "3jf\"%", "d%", "f(d%", "f{d%", "3jw%", "3jf\"l[(", "3jf\"l[{", "3jf\"l])", "3jf\"l]}", "3j2[{", "3jd[{",
  "fadi(", "fada(", "fadib", "fadab", "fada)", "jf2di[", "jf2da[", "jf2di]", "3jdi{", "3jda{", "3jdiB", "3jdaB", "3j2di{", "3j2da{", "3jci{X<esc>",
  "3jfodi\"", "3jfoda\"", "3jdi\"", "3jda\"", "3jfoci\"X<esc>", "3jf'di'", "fadin(", "fadan(", "3jfodil{", "3jfodal(", "3jfodin'", "3jdin\"", "Gdil{", "3jf'dil\"", "3jf'da'", "3jfci'zz<esc>", "3jfovi\"", "3jfova\"", "3jfoyi\"P", "3jfo2di\"",
  "3jfovi(", "3jfova(", "3jfovi(i(", "3jfova(a(", "3jfova(a{", "3jvi{", "3jva{", "3jvi{i{", "di(", "da(", "ci(x<esc>", "jdi[", "yi(P", "fmdi(",
  "diwdiw", "wdiw", "wdaw", "wdiW", "wdaW", "w2diw", "w2daw", "w3diw", "$diw", "jdiw", "jdaw", "jwdiw", "wviw", "wviwiw", "wviwiwiw", "wvaw", "wvawaw", "wviW", "wv2iw", "wciwX<esc>",
  "=G", "jj=j", "gg=G", "3jd0", "3j>>", "3j<lt><lt>", "3j>j", "3j3>>",
})

add("call(one, two(a, b), [3, 4], \"x, y\") end\n<b>bold <i>it</i></b> `tick` 'q'\n", {
  "fodia", "fodaa", "ftdia", "ftdaa", "fydaa", "f3daa", "f3dia", "fadia", "fadib", "fadab", "f3dib", "fodib", "dib", "diq", "fydiq", "fydaq",
  "jdit", "jdat", "jfodit", "jfidit", "jfidat", "jdiq", "j$diq", "jfkdi`", "jfkda`", "jfodi<lt>", "jfoda<lt>", "fovia", "foviaia", "fovaa", "fovib", "fovibib", "jfovit", "jfovitit", "fodi)", "foci(X<esc>", "foda(",
})

-- Operators
add("one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen\n  next line\n\nlast\n", { "gqq", "gqj", "gwj", "gqG", "gqap", "wwgww", "Vjgq" })
add(WORDS, {
  "x", "3x", "99x", "$x", "$xx", "jjx", "X", "llX", "ll2X", "ll9X", "D", "llD", "2D", "jjD", "dw", "2dw", "d2w", "2d2w", "wdw", "wwwdw",
  "$dw", "w99dw", "de", "d2e", "wde", "dE", "dW", "db", "wdb", "$db", "$dB", "jdb", "jwdb", "dge", "wdge", "jwdge", "d$", "lld$", "d2$", "jd^", "j$d^", "j$d0", "jllld0",
  "dd", "jdd", "Gdd", "3dd", "d3d", "2d2d", "99dd", "j99dd", "Gk2dd", "dj", "d2j", "dk", "jdk", "Gdk", "Gdj", "dG", "jdG", "Gdgg", "jjdgg", "jd3G",
  "dfb", "dtb", "dfz", "d2fo", "$dFo", "$dTo", "dfo;", "dfod;", "dtod;", "lldh", "dl", "d3l", "$dl", "d<space>", "$d<space>", "jd<backspace>",
  "jjdw", "jdjP", "jw2dw", "j$dw", "jwdj", "d+", "jd-", "d_", "d3_", "dvj", "dVw", "dvb", "wdvb", "dve", "jlld<C-v>j", "dv$", "wdv0", "lldvh", "dVj",
  "j^d}", "jjjwd}", "jd}", "wd}", "jwd{", "j^d{", "jjjd{",
  "cwX<esc>", "wcwX<esc>", "c2wX<esc>", "ceX<esc>", "cWX<esc>", "jcwX<esc>", "$cwX<esc>", "jjcwX<esc>", "3j3lcwX<esc>", "cbX<esc>", "wcbX<esc>", "ccX<esc>", "jccX<esc>", "j2ccX<esc>", "GccX<esc>", "jjccX<esc>", "c3jX<esc>",
  "llCX<esc>", "CX<esc>", "2CX<esc>", "sX<esc>", "3sX<esc>", "$sXY<esc>", "jjsX<esc>", "c$X<esc>", "jc^X<esc>", "jwc^X<esc>", "ctbX<esc>", "cfzX<esc>", "cGX<esc>", "cc<esc>", "jcc<esc>",
  "yyp", "yyP", "jyyp", "3yyp", "yyG3p", "yyGp", "ywP", "ywp", "yw$p", "yw3P", "yeP", "y$p", "y$P", "jyjp", "jyj", "j$yk", "Gyk", "Gygg", "jwyb", "wyiwP", "jwwyiw", "jYp", "YP", "llyh", "yG", "jyGp", "y}p", "$yTo",
  "ddp", "ddP", "ddjp", "ddGp", "ddGP", "xp", "Xp", "lxP", "dwp", "dwP", "dw$p", "dwjp", "dw3p", "dwjjp", "dd3p", "d$p", "jjddp", "dG", "dGP", "dGp", "dGu", "wdwwP",
  "gUw", "gUU", "gUgU", "jgUU", "2gUU", "gUiw", "wgUiw", "gU$", "gUj", "wgUj", "Gg~k", "g~~", "g~w", "guu", "gUGguj", "gUGwguiw", "g??", "g?w", "jwg?b", "gUgUg~~", "$gUb", "$gUh",
  "~", "3~", "99~", "j~~~", "$~", "jj~", "rX", "3rX", "99rX", "$rX", "$2rX", "jjrX", "r<ret>", "4lr<ret>", "j4lr<ret>", "4l2r<ret>", "lrzl.", "J", "2J", "3J", "jJ", "jjJ", "jJJ", "GJ", "gJ", "jgJ", "3gJ", "99J", "j99J",
  ">>", "j>>", "2>>", "j3>>", ">j", "jjj>k", ">G", "jj>>", "j<lt><lt>", "j<lt><lt><lt><lt>", ">>>>", "><space>", ">}", "j>>.", "wwj>>", "jw>>",
})
add("foo)\n  ) bar\nbaz \n  qux\n\n\nx\n", { "J", "3J", "jjJ", "4jJ", "4j3J", "jjgJ", "VjjJ", "VJ", "vjJ" })

-- Insert
add(WORDS, {
  "iX<esc>", "wiX<esc>", "aX<esc>", "$aX<esc>", "jIX<esc>", "AX<esc>", "jjAX<esc>", "3iab<esc>", "3aab<esc>", "3Aab<esc>", "2IX<esc>",
  "oX<esc>", "joX<esc>", "jo<esc>", "jo<esc>iX<esc>", "jOX<esc>", "jO<esc>", "OX<esc>", "3oX<esc>", "j3oX<esc>", "j2OX<esc>", "GoX<esc>", "jjoX<esc>",
  "iX<esc>.", "iX<esc>..", "iX<esc>j.", "iX<esc>3.", "AX<esc>j.", "AX<esc>jj.", "IX<esc>j.", "oX<esc>.", "oX<esc>j.", "jOX<esc>j.", "3iab<esc>w.", "2ix<esc>w3.",
  "iX<ret>Y<esc>", "wiX<ret>Y<esc>", "jwiX<ret>Y<esc>", "jAX<ret>Y<esc>", "jA<ret><ret>Y<esc>", "jA<ret><esc>", "jwi<ret><esc>", "iX<ret>Y<esc>.", "jAX<ret>Y<esc>jj.",
  "wiabc<backspace>d<esc>", "wi<backspace>X<esc>", "ji<backspace>X<esc>", "wi<backspace><backspace>X<esc>w.", "ab<left>c<esc>", "ab<C-e>X<esc>", "$i<C-a>X<esc>", "wi<del>X<esc>", "wiab<C-b>X<C-f>Y<esc>", "jwiX<C-p>Y<esc>", "iX<C-n>Y<esc>",
  "iabc def<C-w>X<esc>", "jAabc<C-u>X<esc>", "jwwiab<C-u>X<esc>",
  "RXY<esc>", "wRXYZ<esc>", "$RXYZ<esc>", "RXY<esc>w.", "jjRXY<esc>",
  "cwX<esc>w.", "wcwX<esc>w.", "cwX<esc>j.", "dw.", "dw..", "dwj.", "2dw.", "dw3.", "dd.", "ddj.", "2dd.", "x.", "3x.", "x3.", "3x2.", "dfo.", "dtb.", "Dj.", "J.", "~.", "3~.", "rXw.", "r<ret>w.", "diww.", "diwj.", "ciwX<esc>w.", "ciwX<esc>ww.", "ccX<esc>j.", "cc<esc>jjj.",
  "yyp.", "yyp2.", "ywP.", "xp.", "gUww.", "g~~j.", ">>j.", ">jjj.", "sX<esc>l.", "CX<esc>j.", "dwu.", "ciwX<esc>uw.", 
})

-- What selected the text is run again
add("abc defgh ijklmnop qrstuvwxyz abcdefghijk yz\n  next (a, bc) line (def)\nlast\n", {
  "wv2ed0.", "wvfgd2w.", "wvtgd.", "wviwlld2w.", "wviwld2w.", "wvwd2w.", "wvwhd2w.", "wviwowd.", "wviwod2w.", "wviwiwd.", "wvi(d",
  "wv2iwdw.", "wviwcX<esc>2w.", "wviwU2w.", "wviw~2w.", "wviwrx2w.", "wvawd2w.", "wvbd2w.", "wVewd.", "wvelhd2w.",
  "jfavbdfd.", "jfafcvFadfddFa.", "wviwAX<esc>2w.", "wviwIX<esc>2w.", "wvfhdw.", "Vjd.", "Vd.", "yiwwvllllp2w.", "yiwwvep2w.",
  "wv/ij<ret>d.", "wve<esc>gvd2w.", "wvd2w.", "wvlld2w.", "wv3ld2w.", "wv$d0.",
})

-- Undo
add(WORDS, {
  "yypu<C-r>", "ddu<C-r>", "jwwddu<C-r>", "wwJu<C-r>", "jwoX<esc>u<C-r>", "jwOX<esc>u<C-r>", "jwwd0u<C-r>", "wdjju<C-r>", "jwwciwX<esc>u<C-r>", "VjAX<esc>u", "wviwcX<esc>u", "jwgIX<esc>u", "wwgiX<esc>u", "wdwwdwuu<C-r><C-r>", "jgUiwu<C-r>", "wiab<left>c<esc>w.", "wiab<left>c<right>d<esc>w.",
  "jwAX<esc>u", "jwwIX<esc>u", "jwaX<esc>u", "jwiabc<esc>u<C-r>", "lldiwu", "jwwlciwX<esc>u", "jwwd0u", "jwwdbu", "jwwdku", "wwd?foo<ret>u", "jwwlyiw", "jwwyiwu", "wlldwjdwuu", "jwwl>>u", "jwwlgUiwu", "jwwlxu", "jwwlrXu", "jwwl~u", "jwwlJu", "jwoX<esc>u", "jwOX<esc>u", "jwAX<esc>jj.u",
  "dwu", "wwdwu", "jddu", "jwddu", "ddddu", "dddduu", "dddduu<C-r>", "dddduu2<C-r>", "ddw3u", "iX<esc>u", "wiX<ret>Y<esc>u", "joX<esc>u", "jwcwX<esc>u", "jwccX<esc>u", "xxxu", "xxx2u", "3xu", "Ju", "jJu", "jw>>u", "jgUUu", "wgUwu", "j2ddu",
  "jw~u", "jwrXu", "yypu", "jwyypu", "ywPu", "wd3bu", "G2ddu", "jwdGu", "vjdu", "Vjdu", "vjyu", "wvedu", "wvecX<esc>u", "jwVjdu", "j>ju", "iX<esc>iY<esc>u", "dw<C-r>", "dwu<C-r>", "jwddu<C-r>", "iX<esc>u<C-r>", "dwjdwuu<C-r>",
})

-- Visual
add(WORDS, {
  "v", "vl", "v3l", "vw", "vww", "ve", "v$", "v$d", "vjd", "vd", "v3ld", "wvbd", "$vbd", "vjj", "vG", "jvggd", "wvjd", "v$y$p", "vey$p", "wveyP", "vly", "wvby", "vjy", "jwvky", "vx", "vX", "wvX", "vD", "vCX<esc>", "wvjX",
  "veo", "veox", "veold", "veolloh", "wvbo", "vllcX<esc>", "vjcX<esc>", "v$cX<esc>", "vlsX<esc>", "vjRX<esc>", "vlld", "vllrX", "vjrX", "v$rX", "vll~", "vjU", "vju", "vjUgvu", "viwU",
  "vwy", "v0", "$v0", "$v^d", "jv$hy", "v<esc>", "vll<esc>", "vllv", "jv<esc>", "jjv", "jjvd", "jjvy", "jjvyp", "jjvjd", "vfbd", "vtbd", "vtb;d", "vfo;d", "vfo,d", "v%", "v}d", "vjj$d", "v2jd", "v3wd", "vgg", "vggd", "v$jd", "v$jjd",
  "vld.", "vldj.", "vjd.", "vllrXw.", "vjUjj.", "vllcXY<esc>w.", "v$dj.", "vl>", "vj>", "vj2>", "vj<lt>", "vllgvd", "vlldgv", "vll<esc>jgv", "vll<esc>jgvd", "Vj<esc>Ggvd", "vlldugv", "vllygvd",
  "V", "Vd", "Vjd", "Vjjd", "VGd", "jVkd", "jVd", "Vy", "Vyp", "jVyP", "VjyGp", "jwVjy", "jwVy", "VcX<esc>", "jVcX<esc>", "VjcX<esc>", "VsX<esc>", "VU", "Vju", "V~", "jVjrX", "V>", "Vj>", "Vjj>", "Vj><esc>.", "jV<lt>", "Vj=", "VjJ", "VjjJ", "VjK", "jVJ", "jVK", "jVjJ", "jVjK", "VJJ", "VJ<esc>", "jVKd", "VG", "VGo", "Vjod", "Vjoj", "Vjv", "vjV", "vjVd", "Vd.", "Vjd.", "Vj<esc>", "jwVj<esc>", 
  "Viw", "jwVAX<esc>", "jwVIX<esc>", "wvjAX<esc>", "wvjIX<esc>", "Viwd", "Vip", "vipd", "jvip", "jvap", "viwd", "viwy", "jwviwcX<esc>", "wviwp", "yiwwviwp", "yiwwviwpviwp", "yiwwviwpw.", "yyjviwp", "yyjVp", "yiwjVp", "yiwjVpj.", "yjjjVp", "yyjvjp", "yiwwviwP", "yiwwviwPviwP", "yiwjwvep", "ywwvlp",
  "vlyvlp", "v2lyjv2lp", "vllIX<esc>", "vllAX<esc>", "VIX<esc>", "VAX<esc>", "VjIX<esc>", "VjAX<esc>", "vjIX<esc>", "vjAX<esc>", "vjgJ", "VjgJ", "vawd", "wvawd", "vep", "wvegU", "wvegu", "wveg~", "wveg?",
  "vlohd", "wviwoh", "wviwohd", "v<C-a>",
})

-- Blocks
add(WIDE, {
  "jjl<C-v>jld", "jjl<C-v>jl", "jjl<C-v>jlx", "jjl<C-v>jly", "jjl<C-v>jlyP", "jjl<C-v>jlyp", "jjl<C-v>jly$p", "jjl<C-v>jlyGp", "jjl<C-v>jlyG$p", "jjl<C-v>jly3p", "jjl<C-v>jly2P", "jjl<C-v>jlcX<esc>", "jjl<C-v>jlIX<esc>", "jjl<C-v>jlAX<esc>", "jjl<C-v>jjAX<esc>", "jjl<C-v>jjIX<esc>", "jjlll<C-v>jjAX<esc>", "jjlll<C-v>jjIX<esc>",
  "<C-v>jjjjIX<esc>", "<C-v>jjjjAX<esc>", "<C-v>jjjj$AX<esc>", "l<C-v>jjjj$d", "l<C-v>jjjj$y$p", "<C-v>jjj$AX<esc>", "jjl<C-v>j$d", "jjl<C-v>j$cX<esc>", "jjl<C-v>jlrX", "jjl<C-v>jlU", "jjl<C-v>jl~", "jjl<C-v>jlD", "jjl<C-v>jlX", "jjl<C-v>jlC<esc>", "jjl<C-v>jlCX<esc>", "jjl<C-v>jlo", "jjl<C-v>jlO", "jjl<C-v>jlOd", "jjl<C-v>jloh", "jjll<C-v>jhd",
  "jjl<C-v>jl<esc>", "jjl<C-v>jl<esc>gv", "jjl<C-v>jl<esc>gvd", "jjl<C-v>jlIX<esc>.", "jjl<C-v>jlIX<esc>u", "jjl<C-v>jlAX<esc>u", "jjl<C-v>jldu", "jjl<C-v>jld.", "jjl<C-v>jld3G.", "jj<C-v>jlsXY<esc>", "jjl<C-v>jlv", "jjl<C-v>jlV", "jjl<C-v>jlvd", "jjl<C-v>jldP", "jjl<C-v>jldp", "jjl<C-v>j2IX<esc>", "jj<C-v>jIab<backspace>c<esc>", "jj<C-v>jIab<esc>", "4G$<C-v>kd", "4G$<C-v>kkd", "jj<C-v>jl>", "jj<C-v>2jld", "ll<C-v>jjAX<esc>", "jjl<C-v>jlgvd",
  "jjl<C-v>yjP", "yljj<C-v>jp", "yljjl<C-v>jlp", "jj$<C-v>j",
})
add("a\tb\tc\n\tx y\nlong line here\n", { "l<C-v>jd", "ll<C-v>jd", "j<C-v>jd", "dw", "wdw", "j^", "jx", "jllx", "lj", "llj", "lljj", "jjllllk", "jjllllkk", "lllx", "2G$kx", "lrX", "ylp" })
add(UNI, { "x", "lx", "lrX", "lrë", "dw", "wdw", "$x", "2~", "g~~", "gUU", "wx", "jwx", "jw~", "ylP", "lylp", "vld", "vllrX", "lfö", "fïx", "l<C-v>jd", "ll<C-v>jld", "iß<esc>.", "wcwé<esc>", "jlld2l", "tßx", "e", "ee", "$b", "wj", "wwj", "jwk", "AX<esc>", "lsé<esc>", "lRxy<esc>", "dfü", "lllJ", "ea é<esc>" })

-- Numbers
add(NUM, {
  "<C-a>", "5<C-a>", "<C-x>", "20<C-x>", "w<C-a>", "$<C-a>", "j<C-a>", "j5<C-a>", "j<C-x>", "j$<C-a>", "j$<C-x>", "jj<C-a>", "jj<C-x>", "jj9<C-x>", "3j<C-a>", "3j<C-a>.", "3j100<C-x>", "4j<C-a>", "jw<C-a>", "wl<C-a>", "<C-a>w.", "5<C-a>.", "5<C-a>2.",
  "VG<C-a>", "VG5<C-a>", "VG<C-x>", "VGg<C-a>", "VG2g<C-a>", "VGg<C-x>", "vj<C-a>", "wwwvl<C-a>", "wwwl<C-v>jj<C-a>", "Vj<C-a>.", "Vj<C-a>u",
})
add("0\n0\n0\n0\n", { "VGg<C-a>", "jVGg<C-a>", "VG3g<C-a>", "<C-v>Gg<C-a>" })

-- Search
add(FOO, {
  "/foo<ret>", "/foo<ret>n", "/foo<ret>nn", "/foo<ret>nnn", "/foo<ret>N", "/foo<ret>nN", "/zzz<ret>", "?foo<ret>", "?foo<ret>n", "?foo<ret>N", "/BAR<ret>", "/bar<ret>n", "/Bar<ret>", "*", "**", "*n", "*N", "#", "##", "w*", "w#", "wl*", "g*", "g#", "$*", "jw*N", "*``", "d/bar<ret>", "d/bar<ret>.", "d?foo<ret>", "jd?foo<ret>", "jwd?bar<ret>", "y/bar<ret>P", "c/bar<ret>X<esc>", "v/baz<ret>d", "v/baz<ret>", "/foo<ret>dn", "/bar<ret>ggdn", "/bar<ret>GdN", "v*", "wvey", "wve*", "/foo<ret>cgnX<esc>", "/foo<ret>cgnX<esc>.", "/foo<ret>cgnX<esc>..", "/foo<ret>dgn", "/foo<ret>dgn.", "/foo<ret>gn", "/foo<ret>gnd", "/foo<ret>gnU.", "/foo<ret>ggdgN", "/foo<ret>vgnd", "*cgnX<esc>..", "/o\\+<ret>", "/\\vfo+<ret>", "/\\<lt>b<ret>", "/r$<ret>", "/^b<ret>", "/\\vfoo|baz<ret>n", "/a\\zsz<ret>", "/fo\\zeo e<ret>", "/foo.*\\n<ret>", "/\\cBAR<ret>", "/\\CBAR<ret>", "/[ab]a<ret>", "/ba[rz]<ret>n", "/ba.\\ze e<ret>",
})
add("a.b a+b a*b axb\na/b [x] {y} $z\n", { "/a.b<ret>", "/a\\.b<ret>n", "/a+b<ret>", "/a\\*b<ret>", "/\\Va*b<ret>", "/\\Va.b<ret>", "/[x]<ret>", "/\\[x]<ret>", "/{y}<ret>", "/\\v\\{y<ret>", "/\\$z<ret>", "/$z<ret>", "/a\\/b<ret>", "f.*", "jf[*", "j$*", "/\\va.b<ret>n", "/\\v(a)(.)b<ret>n" })

-- Marks and jumps
add(WORDS, {
  "wmajj'a", "wmajj`a", "jwmajjd'a", "jwmaj`a", "wmajd`a", "wmaGd'a", "majd'a", "wmaj0y`aP", "Gmagg``", "G``", "G''", "jwG``", "jwG''", "jwG````", "/last<ret>``", "maddG'a", "jwmaggOX<esc>`a", "jwmaggdd`a", "dwG`.", "jwdwgg`.", "jwiX<esc>gg`.", "jwvey`<lt>", "jwvey`>", "jwvey`[", "jwvey`]", "jwyw`]", "yyjp`]", "jwvel<esc>gg`<lt>", "jwvel<esc>gg`>", "wmajjv`ad", "jwiabc<esc>gg`^", "G<C-o>", "jw3GG<C-o>", "jw3GG<C-o><C-o>", "G<C-o><tab>", "jwG`'",
})

-- Registers
add(WORDS, {
  "\"ayyj\"ap", "\"ayyj\"Ayy\"ap", "\"aywj\"Ayw\"ap", "\"ayyj\"Ayw\"ap", "\"adwj\"aP", "yyjdd\"0p", "yyjdd\"1p", "yyjddp", "dddd\"1p", "dddd\"2p", "dddd\"1pu.", "dddd\"1p.", "dwdd\"-P", "dwyyP", "\"_ddp", "yyj\"_ddp", "\"_dwP", "yiwjw\"_diwP", "\"ayw\"_xP", "d}\"1P", "x\"-p", "dw\"-P", "d$\"-p", "df.\"-p", "\"ayiw\"byy\"ap\"bp", "\"ayyP", "2\"ayy\"aP", "\"a2yyG\"ap", "vey\"0P", "\"zve\"zy\"zP", "yegP", "yegp", "yw2gp", "yygp", "yygP", "yyjgpx", "yjgP", "jyy]p", "jyygg]p", "yyj]p", "yyj[p", "yyj]P", "jyyP[p", "iX<C-r>0<esc>", "yiwA <C-r>0<esc>", "yiwA <C-r>\"<esc>",
})

-- Macros
add(WORDS, {
  "qaxq@a", "qaxq@a@@", "qaxjq2@a", "qadwjq@a@@", "qaAX<esc>jq@a", "qaAX<esc>jq3@a", "qaciwX<esc>wq@a", "qaxqqAlq@a", "qaxlqj@a.", "qaIX<esc>jq@au", "qadfoq@a", "qafzxq@a", "qaxqu@a", "qaA!<esc>jq9@a", "qalxq99@a", "qad/ba<ret>xq@a", "qaxjq9@au", "qaf,;xq@a", "qa/zzz<ret>xq@a",
})

-- Surround
do
  add("foo \"bar baz\" (qux) [a, b] {c}\n  call( one ) <lt>\n'x' end\n", {
    "ysiw)", "ysiw(", "ysiwb", "ysiw]", "ysiw[", "ysiw}", "ysiw{", "ysiw\"", "ysiw'", "ysiw*", "ysiw>", "ys$)", "yse\"", "ys2w\"", "yss)", "jyss)", "yss\"", "ysf\"|",
    "wwds\"", "ds\"", "f(ds(", "f(ds)", "f[ds]", "f{ds}", "fqds)", "fqds(", "jfods)", "jfods(", "jjds'", "jjlds'",
    "wwcs\"'", "wwcs\")", "wwcs\"(", "fqcs)]", "fqcs)[", "fqcs)\"", "facs]}", "facs])", "jfocs()", "jfocs)(", "jfocs(]", "fqcsb]",
    "ysiw)w.", "ysiw)u", "wwcs\"'u", "wwds\".", "viwS)", "viwS(", "viwS\"", "v$S)", "wwviwS]", "VS)", "VjS)", "vjS\"",
  })
end

-- The command line
add(LIST, {
  ":3<ret>", ":$<ret>", ":2d<ret>", ":d<ret>", "j:d<ret>p", ":2,4d<ret>", ":2,4d<ret>p", ":%d<ret>", ":2,$d<ret>", ":.,+1d<ret>", "j:.,$d<ret>", "jj:-1d<ret>", ":2;+1d<ret>", ":d 3<ret>", ":d a<ret>\"ap", ":2d a<ret>:3d A<ret>\"ap", ":2y<ret>p", ":2,3y a<ret>G\"ap", ":/three/d<ret>", ":/three/,/five/d<ret>", "G:?two?d<ret>", "jmajj:'a,.d<ret>", ":1,2j<ret>", ":j<ret>", ":1,3j!<ret>", ":%j<ret>", ":j3<ret>", ":m$<ret>", ":m2<ret>", ":3m0<ret>", ":2,3m$<ret>", ":4,5m0<ret>", ":2,3m4<ret>", "jj:m0<ret>", "jj:m-2<ret>", ":m+1<ret>", ":t.<ret>", ":2t$<ret>", ":2,3t0<ret>", ":1,2t3<ret>", ":co3<ret>", ":2,3><ret>", ":2,3>><ret>", ":><ret>", ":2,3><ret>:2,3<lt><ret>",
  ":sort<ret>", ":sort!<ret>", ":2,5sort<ret>", ":%sort<ret>", ":2,3normal AX<ret>", ":%normal AX<ret>", ":normal AX<ret>", ":%norm Iab<ret>", ":2,4norm! x<ret>", ":%normal AX<ret>u", ":%norm ddp<ret>", ":g/o/d<ret>", ":g/o/normal AX<ret>", ":v/o/d<ret>", ":g!/o/d<ret>", ":g/o/s/o/0/<ret>", ":g/o/m0<ret>", ":g/^/m0<ret>", ":g/o/t.<ret>", ":g/t/j<ret>", ":g/o/d<ret>u", ":g/o/normal AX<ret>u", ":g/f/normal ciwX<ret>", ":2,4g/o/d<ret>", ":g/^f/s/$/!/<ret>", ":g/o/d<ret>p", ":g/two/.,+1d<ret>", ":g/o/><ret>",
  "Vj:d<ret>", "jVjj:s/e/E/<ret>", "jVj:normal AX<ret>", "vj:j<ret>", "Vj:m$<ret>", ":2ma a<ret>'a", ":3k a<ret>'a", ":2<ret>:d<ret>u", ":2d|3d<ret>", ":2d | $d<ret>", ":yy:3pu<ret>", "yy:$pu<ret>", "yy:2pu!<ret>", "yiw:3put<ret>", ":2d<ret>@:", ":2d<ret>@:@@", ":undo<ret>", "dd:undo<ret>", "dd:u<ret>:redo<ret>",
})
add(FOO, {
  ":s/foo/X/<ret>", ":s/foo/X/g<ret>", ":%s/foo/X/<ret>", ":%s/foo/X/g<ret>", ":%s/foo/X<ret>", ":%s/foo//g<ret>", ":%s/foo<ret>", ":s/zzz/X/<ret>", ":%s/foo/[&]/g<ret>", ":%s/\\(foo\\) \\(bar\\)/\\2 \\1/<ret>", ":%s/\\v(foo) (bar)/\\2 \\1/<ret>", ":%s/\\v(\\w+) (\\w+)/\\2 \\1/<ret>", ":%s/\\v(\\w+)$/<lt>\\1>/<ret>", ":%s/\\v^/> /<ret>", ":%s/$/;/<ret>", ":%s/ /\\r/<ret>", ":%s/ /\\r/g<ret>", ":%s/\\n/,/<ret>", ":%s/\\n//<ret>", ":s/\\n/ /<ret>", ":%s/\\vfoo|bar/X/g<ret>", ":%s/FOO/X/g<ret>", ":%s/Foo/X/g<ret>", ":%s/Foo/X/gi<ret>", ":%s/foo/X/gI<ret>", ":%s/foo/\\u&/g<ret>", ":%s/foo/\\U&/g<ret>", ":%s/\\v(f)(oo)/\\U\\1\\E\\2/g<ret>", ":%s/\\v(f)(oo) (b)/\\U\\1\\e\\2 \\u\\3/g<ret>", ":%s#foo#a/b#g<ret>", ":%s/foo/a\\/b/g<ret>", ":%s/o\\{2}/0/g<ret>", ":%s/\\vo{2}/0/g<ret>", ":%s/\\vo{-1,}/0/g<ret>", ":%s/fo\\zso/0/g<ret>", ":%s/foo\\ze bar/X/g<ret>", ":%s/\\<lt>foo\\>/X/g<ret>", ":%s/\\v<lt>foo>/X/g<ret>", ":2s/foo/X/<ret>", ":2,3s/foo/X/<ret>", ":1,2s/foo/X/g<ret>", ":s/foo/X/|s/bar/Y/<ret>", ":%s/foo/X/g|2d<ret>", ":%s/foo/X/g<ret>u", ":%s/foo/X/g<ret>uu", ":s/foo/X/<ret>j:s<ret>", ":s/foo/X/<ret>j&", ":s/o/X/g<ret>j:&&<ret>", ":s/o/X/g<ret>j:&<ret>", ":s/foo/X/<ret>g&", ":s/foo/X/<ret>:%s//Y/<ret>", "/bar<ret>:%s//Y/<ret>", "/bar<ret>:%s//~&/<ret>", ":s/foo/X/<ret>:s/bar/~y/<ret>", ":%s/foo/X/n<ret>", ":%s/foo/X/gc<ret>ynya", ":%s/foo/X/gc<ret>yq", ":%s/foo/X/gc<ret>yl", ":%s/foo/X/gc<ret>nna", ":%s/foo/X/gc<ret>a", ":%s/foo/X/gc<ret>yyyy", ":%s/foo/X/gc<ret>yyyyu", ":%s/foo/X/g<ret>n", ":s/foo/X/<ret>n", ":s/foo/X/e<ret>", ":s/zzz/X/e<ret>", "Vj:s/foo/X/g<ret>", "jV:s/foo/X/<ret>", ":%s/o*/-/g<ret>", ":%s/x*/-/g<ret>", ":%s/[aeiou]/*/g<ret>", ":%s/[^a-z ]/*/g<ret>", ":%s/\\s/_/g<ret>", ":%s/\\s\\+/_/g<ret>", ":%s/\\v\\s+/_/g<ret>", ":%s/\\vfoo.*/<lt>&>/<ret>", ":%s/.*/\"&\"/<ret>", ":%s/\\v(.)(.)/\\2\\1/g<ret>", ":%s/foo\\n/X/<ret>", ":%s/foo\\_s/X/g<ret>", ":%s/foo/&&/g<ret>", ":%s/foo/\\&/g<ret>", ":%s/foo/\\\\/g<ret>", ":%s/foo/\\t/g<ret>", ":%s/foo/X/2<ret>", ":s/foo/X/ 2<ret>", ":%s/\\v%(foo|baz) (\\w+)/\\1/<ret>", ":%s/\\cFOO/X/g<ret>", ":%s/\\CFOO/X/g<ret>", ":%s/a\\|b/X/g<ret>",
})

-- Multicursors
add(FOO, {
  "Qj", "Qjx", "QjQx", "QjQjxx", "QjQjx<esc>", "wQjQx<esc>", "QjjQiX<esc><esc>", "QjjQcwX<esc><esc>", "QjjQAX<esc><esc>", "QjjQ~<esc>", "QjjQdw<esc>", "QjjQx.<esc>", "QjQxu<esc>",
  "zqwx<esc>", "zqjx<esc>", "zqjIX<esc><esc>", "zqjAX<esc><esc>", "jzqjx<esc>", "zqex<esc>", "zq$x<esc>", "zq2wx<esc>", "zq*x<esc>", "zq*cwX<esc><esc>", "zq*dw<esc>", "zq*gvd<esc>", "zq*gvcZZ<esc><esc>", "/foo<ret>zqnx<esc>", "/foo<ret>zqncwX<esc><esc>", "/ba<ret>zqnx<esc>", "/foo<ret>zqgnx<esc>", "wzq*x<esc>",
  "VjQx<esc>", "VjjQIX<esc><esc>", "VjjQAX<esc><esc>", "vjQx<esc>", "Vjzqwx<esc>", "VGzqwx<esc>", "<C-v>jlzqlx<esc>", "l<C-v>jlzqlrX<esc>", "VjjQyiwP<esc>", "VjjQyiw$p<esc>", "VjjQ>><esc>", "VjjQgUiw<esc>", "VjjQwx<esc>", "VjjQ$x<esc>", "VjjQ0iab<esc>.<esc>", "VjjQg<C-a><esc>", "VjjQ5g<C-a><esc>", "VjjQoX<esc><esc>", "VjjQrX<esc>", "VjjQsXY<esc><esc>", "VjjQvly$p<esc>",
  "zq*q=wx<esc>", "zq*q=$x<esc>", "Q1Qjx<esc>", "Q2Qjx<esc>", "QQjx<esc>", "QjQjQ]Cx<esc>", "QjQjQ[Cx<esc>", "wQjQj]Cx<esc>",
})

local function termcodes(keys)
  keys = keys:gsub("<(%w+)>", function(k)
    local names = { ret = "<CR>", minus = "-", backspace = "<BS>", gt = ">" }
    return names[k]
  end)
  return vim.api.nvim_replace_termcodes(keys, true, true, true)
end

local function run(case)
  vim.cmd("silent! enew!")
  local buf = vim.api.nvim_get_current_buf()
  local lines = vim.split(case.text, "\n")
  table.remove(lines)
  local undolevels = vim.bo.undolevels
  vim.bo.undolevels = -1
  vim.api.nvim_buf_set_lines(buf, 0, -1, true, lines)
  vim.bo.undolevels = undolevels
  for r in ("abz0123456789\"-"):gmatch(".") do
    pcall(vim.fn.setreg, r, {})
  end
  vim.fn.setreg("/", "")
  vim.api.nvim_win_set_cursor(0, { 1, 0 })
  vim.cmd("clearjumps")
  local keys = termcodes(case.keys)
  vim.api.nvim_feedkeys(keys, "tx", false)
  local mode = vim.fn.mode()
  local at = vim.api.nvim_win_get_cursor(0)
  case.after = table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, true), "\n") .. "\n"
  if mode == "n" then
    -- What the screen's next update does.
    local line = vim.api.nvim_get_current_line()
    at[2] = math.min(at[2], math.max(vim.fn.byteidx(line, vim.fn.strchars(line) - 1), 0))
  end
  case.cursor = { at[1] - 1, at[2] }
  case.mode = ({ v = "extend", V = "visual-line", ["\22"] = "visual-block" })[mode] or "normal"
  if mode ~= "n" then
    vim.api.nvim_feedkeys("\27", "tx", false)
  end
  vim.cmd("bwipeout! " .. buf)
end

-- Multicursors act between typed keys, so these need a Neovim that is typed
-- to.
local here = vim.fn.fnamemodify(debug.getinfo(1, "S").source:sub(2), ":p:h")
local typed = vim.fn.jobstart({
  "nvim", "--embed", "--headless", "--clean", "--cmd", "let g:setup_only = 1", "-S", here .. "/neovim.lua",
}, { rpc = true })

local function run_typed(case)
  local ask = function(...)
    return vim.rpcrequest(typed, ...)
  end
  ask("nvim_command", "silent! enew!")
  local lines = vim.split(case.text, "\n")
  table.remove(lines)
  ask("nvim_buf_set_lines", 0, 0, -1, true, lines)
  ask("nvim_win_set_cursor", 0, { 1, 0 })
  local keys = case.keys
  while keys ~= "" do
    local key = keys:match("^<[^>]+>") or keys:sub(1, 1)
    keys = keys:sub(#key + 1)
    ask("nvim_input", key == "<ret>" and "<CR>" or key)
    ask("nvim_get_mode")
    vim.wait(2)
  end
  vim.wait(10)
  local at = ask("nvim_win_get_cursor", 0)
  case.after = table.concat(ask("nvim_buf_get_lines", 0, 0, -1, true), "\n") .. "\n"
  case.cursor = { at[1] - 1, at[2] }
  case.mode = "normal"
  ask("nvim_input", "<Esc><Esc><C-l>")
  ask("nvim_get_mode")
  vim.wait(2)
end

local out, seen = {}, {}
for _, case in ipairs(cases) do
  local id = case.text .. "\0" .. case.keys
  if case.keys ~= "" and not seen[id] then
    seen[id] = true
    local many = case.keys:find("Q") or case.keys:find("zq")
    local ok, err = pcall(many and run_typed or run, case)
    if ok then
      out[#out + 1] = vim.json.encode({ case.text, case.keys, case.after, case.cursor, case.mode })
    else
      io.stderr:write(case.keys .. ": " .. tostring(err) .. "\n")
    end
  end
end
local file = assert(io.open(here .. "/neovim.json", "w"))
file:write("[\n" .. table.concat(out, ",\n") .. "\n]\n")
file:close()
io.stderr:write(#out .. " cases\n")
vim.cmd("qa!")
