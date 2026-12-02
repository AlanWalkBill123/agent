# Third-party notices

## monitor-agent-win

Parts of `src/windows/collect.rs` are adapted from monitor-agent-win
(https://github.com/Yeqingky/monitor-agent-win), an independent Windows port
of this agent:
- reading CPU times
- the boot identifier
- naming hypervisors from their CPUID signature
- the firmware hints

The service management, the installer, the permission model, memory, page
file, disk, load, socket counting, address selection and the network
adapter rules were written anew for this fork. They are not taken from that
project.

That project is distributed under the following licence:

```
MIT License

Copyright (c) 2026 stqfdyr
Copyright (c) 2026 Yeqingky

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
