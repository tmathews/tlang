" Vim filetype plugin
" Language: tlang (.tl)

if exists("b:did_ftplugin")
  finish
endif
let b:did_ftplugin = 1

" Tabs indent, spaces align: Tab inserts a tab at the start of a line and
" spaces after code.
setlocal noexpandtab tabstop=4 shiftwidth=0 softtabstop=0
inoremap <buffer> <expr> <Tab> strpart(getline('.'), 0, col('.') - 1) =~ '^\s*$' ? "\t" : repeat(' ', &ts - strdisplaywidth(strpart(getline('.'), 0, col('.') - 1)) % &ts)
setlocal commentstring=//\ %s comments=://
setlocal formatoptions-=t formatoptions+=croqlj
setlocal suffixesadd=.tl

" :TlangFmt runs the buffer through `tlang fmt -`; on a syntax error it
" shows the error and leaves the buffer alone.
command! -buffer -bar TlangFmt call s:Fmt()

let b:undo_ftplugin = "setl et< sw< sts< ts< cms< com< fo< sua< | silent! iunmap <buffer> <Tab> | silent! delcommand -buffer TlangFmt"

if exists("*s:Fmt")
  finish
endif

function! s:Fmt() abort
  let lines = getline(1, '$')
  let out = systemlist(get(g:, 'tlang_fmt_cmd', 'tlang fmt -'), lines)
  if v:shell_error
    echohl ErrorMsg | echo join(out, "\n") | echohl None
    return
  endif
  if out ==# lines
    return
  endif
  let view = winsaveview()
  call setline(1, out)
  if line('$') > len(out)
    silent execute (len(out) + 1) . ',$delete _'
  endif
  call winrestview(view)
endfunction
