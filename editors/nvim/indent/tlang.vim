" Vim indent file
" Language: tlang (.tl)
"
" One level in after a line that leaves a bracket open, one level out on a
" line that starts by closing one. Indentation is tabs; a continued line
" (after a trailing && + ...) lines up with its expression using the
" statement's tabs and then spaces.

if exists("b:did_indent")
  finish
endif
let b:did_indent = 1

setlocal autoindent nosmartindent nocindent
setlocal indentexpr=GetTlangIndent()
setlocal indentkeys=0{,0},0),0],!^F,o,O,e

" Vim fills an indent with as many tabs as fit, so a continued line is
" given its tabs-then-spaces once the change is done.
let b:tlang_align = []
augroup tlang_indent
  autocmd! * <buffer>
  autocmd TextChanged,TextChangedI <buffer> call s:FixAlign()
augroup END

let b:undo_indent = "setl ai< si< cin< inde< indk< | exe 'au! tlang_indent * <buffer>' | unlet! b:tlang_align"

if exists("*GetTlangIndent")
  finish
endif

" Whether a line is in a """ block, up to and including its closing """
function! s:InRaw(lnum) abort
  let col = match(getline(a:lnum), '\S') + 1
  return col > 0 && synIDattr(synID(a:lnum, col, 1), 'name') ==# 'tlangRawString'
endfunction

" The line a """ block opens on
function! s:RawOpen(lnum) abort
  let lnum = a:lnum
  while lnum > 1 && s:InRaw(lnum)
    let lnum -= 1
  endwhile
  return lnum
endfunction

" A line without its strings and comment. Of a """ block, only the code
" after the closing """ counts.
function! s:Code(lnum) abort
  if s:InRaw(a:lnum)
    return getline(a:lnum) =~ '^\s*"""' ? substitute(getline(a:lnum), '^\s*"""', '', '') : ''
  endif
  let line = substitute(getline(a:lnum), '"\%([^"\\]\|\\.\)*"', '""', 'g')
  return substitute(line, '//.*$', '', '')
endfunction

" Whether a line ends with a binary operator, so the statement goes on
function! s:Continues(lnum) abort
  return a:lnum > 0 && s:Code(a:lnum) =~ '\%(&&\|||\|[-+*/%<>=!]=\=\|<<\)\s*$'
endfunction

" The first line of the statement a line belongs to
function! s:StmtStart(lnum) abort
  let lnum = s:RawOpen(a:lnum)
  while s:Continues(prevnonblank(lnum - 1))
    let lnum = s:RawOpen(prevnonblank(lnum - 1))
  endwhile
  return lnum
endfunction

" Indents v:lnum to col with the tabs of the statement starting at start,
" then spaces. Returns the indent for Vim to set, and queues the fix.
function! s:Align(start, col) abort
  let tabs = matchstr(getline(a:start), '^\s*')
  let width = strdisplaywidth(tabs)
  if a:col < width
    return a:col
  endif
  let ws = tabs . repeat(' ', a:col - width)
  if matchstr(getline(v:lnum), '^\s*') ==# ws
    return -1
  endif
  call add(b:tlang_align, [v:lnum, ws])
  return a:col
endfunction

" Rewrites the queued lines' indents, if they're still what Vim set
function! s:FixAlign() abort
  if empty(get(b:, 'tlang_align', []))
    return
  endif
  let queued = b:tlang_align
  let b:tlang_align = []
  for [lnum, ws] in queued
    let line = getline(lnum)
    let old = matchstr(line, '^\s*')
    if old ==# ws || strdisplaywidth(old) != strdisplaywidth(ws)
      continue
    endif
    silent! undojoin
    call setline(lnum, ws . line[len(old) :])
    if lnum == line('.')
      call cursor(lnum, max([1, col('.') + len(ws) - len(old)]))
    endif
  endfor
endfunction

function! GetTlangIndent() abort
  " A """ block's text is the string's value: leave it as written
  if s:InRaw(v:lnum)
    return -1
  endif
  let lnum = prevnonblank(v:lnum - 1)
  if lnum == 0
    return 0
  endif
  let closer = getline(v:lnum) =~ '^\s*[})\]]'

  " The previous line without the closers it starts with
  let prev = substitute(s:Code(lnum), '^\s*[})\]]*', '', '')
  let opens = len(substitute(prev, '[^{([]', '', 'g'))
  let closes = len(substitute(prev, '[^})\]]', '', 'g'))

  if opens > closes
    let ind = indent(s:StmtStart(lnum)) + shiftwidth()
  elseif s:Continues(lnum)
    let start = s:StmtStart(lnum)
    if start != lnum
      return s:Align(start, indent(lnum))
    endif
    " First continuation: line up with the expression after return, if, = ...
    let line = getline(s:RawOpen(lnum))
    let end = matchend(line, '^\s*\%(return\|if\|for\|assert\|fail\)\s\+')
    if end < 0
      let end = matchend(line, '^\s*[^"=]\{-}[^=!<>]=\s*')
    endif
    if end <= 0 || end >= len(line)
      return indent(start) + shiftwidth()
    endif
    return s:Align(start, strdisplaywidth(line[: end - 1]))
  elseif closes > opens
    " It closed a ( or [ opened on an earlier line: back to that statement
    let ind = indent(s:StmtStart(lnum))
    let col = match(getline(lnum), '.*\zs[)\]]')
    if col >= 0
      let view = winsaveview()
      call cursor(lnum, col + 1)
      let open = searchpair('[([]', '', '[)\]]', 'bW',
            \ 'synIDattr(synID(line("."), col("."), 0), "name") =~? "string\\|comment"')
      call winrestview(view)
      if open > 0
        let ind = indent(s:StmtStart(open))
      endif
    endif
  else
    let ind = indent(s:StmtStart(lnum))
  endif

  return closer ? ind - shiftwidth() : ind
endfunction
