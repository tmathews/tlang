" Vim syntax file
" Language: tlang (.tl)

if exists("b:current_syntax")
  finish
endif

syn keyword tlangDecl        sig enum union opaque extern func var const test namespace
syn keyword tlangConditional if else match
syn keyword tlangRepeat      for in
syn keyword tlangStatement   return break continue defer
syn keyword tlangException   assert fail
syn keyword tlangBoolean     true false
syn keyword tlangType        int float bool str task
syn keyword tlangOperator    ready get is

" Names: what a declaration introduces, calls and constructions, ui::name
syn match tlangCall      "\<\h\w*\ze\s*("
syn match tlangTypeDef   "\%(\<\%(sig\|enum\|union\|opaque\)\s\+\)\@<=\h\w*"
syn match tlangFuncDef   "\%(\<func\s\+\)\@<=\h\w*"
syn match tlangNamespace "\<\h\w*\ze::"
syn match tlangConstant  "\<\u[A-Z0-9_]\+\>"

syn match tlangOperator  "<<\|#\|\.\."
" `..body` in a sig embeds body's fields; `..other` in a union, its members
syn match tlangEmbed     "^\s*\zs\.\.\h\w*"
syn match tlangEmbed     "\%({\|,\)\s*\zs\.\.\h\w*"

" Numbers: 1_000 0xff 0b1010 1.5 1e-3 2.5e10
syn match tlangNumber "\<\d[0-9_]*\>"
syn match tlangNumber "\<0x[0-9a-fA-F_]\+\>"
syn match tlangNumber "\<0b[01_]\+\>"
syn match tlangFloat  "\<\d[0-9_]*\.\d[0-9_]*\%([eE][+-]\=\d[0-9_]*\)\=\>"
syn match tlangFloat  "\<\d[0-9_]*[eE][+-]\=\d[0-9_]*\>"

" Strings are one line; a """ block is raw text up to a line starting with """
syn match  tlangEscape    contained +\\\%([ntr\\"0]\|u{\x\+}\)+
syn match  tlangEscapeErr contained +\\\%([ntr\\"0]\|u{\x\+}\)\@!.\=+
syn region tlangString    start=+"+ skip=+\\\\\|\\"+ end=+"+ end=+$+ contains=tlangEscape,tlangEscapeErr,@Spell
syn region tlangRawString start=+"""\s*$+ end=+^\s*"""+ contains=@Spell
" cscript's `strings` are an error in tlang
syn match  tlangError     "`[^`]*`\="

syn keyword tlangTodo    contained TODO FIXME XXX NOTE
syn match   tlangComment "//.*$" contains=tlangTodo,@Spell

syn sync minlines=200

hi def link tlangDecl        Keyword
hi def link tlangConditional Conditional
hi def link tlangRepeat      Repeat
hi def link tlangStatement   Statement
hi def link tlangException   Exception
hi def link tlangBoolean     Boolean
hi def link tlangType        Type
hi def link tlangCall        Function
hi def link tlangTypeDef     Type
hi def link tlangFuncDef     Function
hi def link tlangNamespace   Include
hi def link tlangConstant    Constant
hi def link tlangOperator    Operator
hi def link tlangEmbed       PreProc
hi def link tlangNumber      Number
hi def link tlangFloat       Float
hi def link tlangEscape      SpecialChar
hi def link tlangEscapeErr   Error
hi def link tlangString      String
hi def link tlangRawString   String
hi def link tlangError       Error
hi def link tlangTodo        Todo
hi def link tlangComment     Comment

let b:current_syntax = "tlang"
