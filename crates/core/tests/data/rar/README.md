# RAR samples

Test files made by other projects, copied unchanged (libarchive's were uudecoded). Nothing here is fetched at test time.
None of them was made by tinker-archive. Coverage and gaps are listed in `docs/rar.md`.

| Folder | Source | Commit | Licence |
|---|---|---|---|
| `libarchive/` | `libarchive/test/test_read_format_rar*.uu` in https://github.com/libarchive/libarchive | 2d3a853910193791ca11e71784542603e17f4924 | BSD 2-clause |
| `rarfile/` | `test/files/` in https://github.com/markokr/rarfile | d2f7df6fc843dae356fd6b0a85971dc36fd6e757 | ISC |
| `sharpcompress/` | `tests/TestArchives/Archives/` in https://github.com/adamhathcock/sharpcompress | a4f65fdd1c4c8eae0b397293c786ae574d1fc780 | MIT |

Passwords, as the sources' own tests give them: `12345678` for libarchive's three
`test_read_format_rar_encryption_*` files and `password` for its other encrypted ones; `password` for rarfile's `*psw*`;
for SharpCompress, `test` for `Rar5.solid.encrypted_headers.rar`, and `Abcdefghij0123456789KLMNOPQRS` and `パスワード`
for the two `Rar.encrypted_*_password.rar`. In `test_read_format_rar4_encrypted.rar`, `d.txt` has a password of its own
that is not known; 7-Zip rejects `password` for it too.

`expected.txt` records what comes out of every sample: see `tests/rar.rs`.

## Licences

### libarchive

    Copyright (c) 2003-2018 <author(s)>
    All rights reserved.

    Redistribution and use in source and binary forms, with or without
    modification, are permitted provided that the following conditions
    are met:
    1. Redistributions of source code must retain the above copyright
       notice, this list of conditions and the following disclaimer
       in this position and unchanged.
    2. Redistributions in binary form must reproduce the above copyright
       notice, this list of conditions and the following disclaimer in the
       documentation and/or other materials provided with the distribution.
    
    THIS SOFTWARE IS PROVIDED BY THE AUTHOR(S) ``AS IS'' AND ANY EXPRESS OR
    IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES
    OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED.
    IN NO EVENT SHALL THE AUTHOR(S) BE LIABLE FOR ANY DIRECT, INDIRECT,
    INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT
    NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
    DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
    THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
    (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF
    THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

### rarfile

    
    Copyright (c) 2005-2026 Marko Kreen <markokr@gmail.com>
    
    Permission to use, copy, modify, and/or distribute this software for any
    purpose with or without fee is hereby granted, provided that the above
    copyright notice and this permission notice appear in all copies.
    
    THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
    WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
    MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
    ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
    WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
    ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
    OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
    

### SharpCompress

    The MIT License (MIT)
    
    Copyright (c) 2014  Adam Hathcock
    
    Permission is hereby granted, free of charge, to any person obtaining a copy
    of this software and associated documentation files (the "Software"), to deal
    in the Software without restriction, including without limitation the rights
    to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
    copies of the Software, and to permit persons to whom the Software is
    furnished to do so, subject to the following conditions:
    
    The above copyright notice and this permission notice shall be included in
    all copies or substantial portions of the Software.
    
    THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
    IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
    FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
    AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
    LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
    OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
    THE SOFTWARE.
