# T for Neovim

Highlighting, indentation and editing settings for `.tl` files.

- `syntax/tlang.vim`: keywords, types, declared names, calls, `ui::` names,
  `SCREAMING_CASE` constants, numbers, strings and `"""` blocks. Backtick
  strings, which T doesn't have, show as errors.
- `indent/tlang.vim`: tabs indent, spaces align. One tab in after an open
  `{`, `(` or `[`; a line continued after `&&`, `||`, `+` ... lines up with
  its expression using the statement's tabs, then spaces. Lines inside a
  `"""` block are left as written, since their indentation is the string's.
- `ftplugin/tlang.vim`: tabs at width 4, `//` comments, and a Tab key that
  inserts a tab at the start of a line and spaces after code. `:TlangFmt`
  formats the buffer with `tlang fmt` (set `g:tlang_fmt_cmd` if `tlang`
  isn't on the path). To format on save:
  `autocmd BufWritePre *.tl TlangFmt`.

## Install

Copy the three directories into `~/.config/nvim/`, or put this directory on
the runtime path. Neovim reads `.tl` as Teal by default, so map it too:

```lua
vim.opt.runtimepath:append("/path/to/tlang/editors/nvim")
vim.filetype.add({ extension = { tl = "tlang" } })
```
