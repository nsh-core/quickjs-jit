# QuickJS integration patches

Patches in this directory are applied in lexical order to the public QuickJS
submodule baseline after its sources are copied into Cargo's `OUT_DIR`.

The baseline is quickjs-ng `d7215b0` (v0.18.0). It was `0fdea21` (v0.16.2 plus
26 commits, the revision rquickjs 0.14.0 pins) until the patches were rebased
onto v0.18.0; that rebase applied textually and only 0029 needed a change
(0.18 passes `JSContext *` to `JSInterruptHandler`). The patches were written against v0.15.1 (`fd0a021`) and
rebased onto it one by one; `0033-quickjs-ng-0.16.patch` holds what 0.16 needs
beyond the textual rebase (see below). Regenerate this directory and the
fingerprints in `build_support/patch.rs` from a branch of `sys/quickjs` with
one commit per patch with `scripts/regen-quickjs-patches.py BRANCH`.

`0001-rquickjs-jit.patch` is generated from quickjs-ng v0.15.1 (`fd0a021`)
through the reviewed rquickjs JIT integration commits ending at `eb389a3`.
`0002-runtime-feedback.patch` adds the versioned runtime type-feedback ABI and
interpreter probes without changing the pinned upstream baseline.
`0012-shape-retention.patch` retains shared plain-object shapes observed by JIT
feedback so short-lived receivers can reuse their property guards. Each context
has at most 64 entries and a 16 KiB storage budget, including cache metadata,
shape backing storage, and conservatively charged property atoms (excluding
allocator overhead). GC traces the retained shapes; context destruction, JIT
detach, and Object class-prototype replacement release them.
`0013-feedback-gate.patch` skips arithmetic feedback collection when no backend
is listening. Recording rechecks suspension after primitive conversions, which
can reenter JavaScript or host callbacks.
`0014-inactive-probes.patch` also gates call, return, branch, and conversion
feedback, and initializes reserved native helper slots only on native entry.
`0015-cold-object-probes.patch` gates property and call-site probes before
entering their recorders, avoiding calls for functions with disabled feedback.

`0017-shape-generation.patch` replaces per-access descriptor hashing with a
lazy, nonzero runtime-unique shape token. Feedback assigns tokens; descriptor
mutations clear them, including callback windows between preparation and the
actual mutation. New and cloned shapes start unobserved. Copy-on-write leaves
unchanged shared shapes valid. The runtime counter never resets or wraps;
exhaustion suppresses observations for new shapes instead of reusing tokens.
Native guards compare the live shape pointer and token using the append-only,
fingerprinted ABI 1.21 property-layout descriptor. A zero token always misses.
On this 64-bit build the shape header grows from 64 to 72 bytes and the runtime
adds one eight-byte counter; no allocation or retained receiver is introduced.

Patch number 0016 is intentionally absent: the helper-PC cache experiment was
removed after regression measurements. Frozen benchmark evidence retains that
experiment; production uses the prior validated-PC cursor without its extra
eight bytes per bytecode object.

`0018-inline-frame-recovery.patch` adds the ABI 1.22 versioned inline-recovery
table. Native callers can enter bounded runtime-owned shadow frames, check the
callee identity, and either leave normally or resume in the interpreter after
deoptimization or an exception. Recovery preserves QuickJS ownership and
stack effects, supports nested inline frames, and caps each runtime at 16
frames and 1 MiB of shadow-frame storage.

`0019-array-feedback.patch` adds ABI 1.23 pre-effect array-mode observations at
element loads, element stores and length reads. The existing feedback event
layout is unchanged: a finite mode occupies `slot`, and access/hazard masks
occupy `flags`. Observations retain no receiver pointers and do not replace
native class, buffer, storage, bounds or observable-property guards. Fixed
views over resizable buffers are detected from the backing buffer even when
the view does not track its length.

`0020-typed-array-guard.patch` adds the ABI 1.24 versioned typed-array leaf
guard. Feedback only selects an Int32Array or Float64Array candidate; the leaf
then revalidates the live receiver, exact built-in `length` lookup, fixed
non-resizable and non-shared backing, attachment, mutability, byte bounds and
data pointer before returning `{ data, count, mode }`. The table advertises
zero effects and the receiver is passed by pointer so generated calls do not
depend on platform-specific aggregate argument classification.

`0021-helper-boundary.patch` makes helper-boundary PC validation O(1). Each
bytecode lazily builds an instruction-boundary bitmap (`byte_code_len / 8 + 1`
bytes, runtime-allocated, freed with the bytecode and reported in
`JS_ComputeMemoryUsage`) using exactly the linear scan's decoding rules; if
the allocation fails the previous validated-PC scan answers instead. Helper
frame validation keeps every identity, ABI and stack check but inlines the
pending-exception test and moves rejection out of line.
`JS_JitInlineEnter` no longer rescans the call and continuation PCs (the frame
PC is already a proven boundary and the continuation is proven as the next
one) and reserves shadow frames from a runtime-owned LIFO arena (grown only
while empty, at most the 1 MiB inline budget plus alignment, released with the
runtime) with heap fallback; sanitizer builds always use the heap. No public
ABI or struct layout visible to the bindings changes.

`0022-inline-refcount.patch` pins the reference-count header that generated
code now updates in place. Static assertions require every payload a
`JS_VALUE_HAS_REF_COUNT` value can address (objects, bytecode, strings, ropes,
symbols, BigInts and modules) to start with the C `int` count, and the ABI
value-layout fingerprint additionally hashes its offset and width. Native code
increments the count for DUP, decrements it for FREE while other references
remain, and still calls `JS_JitHelperFree` for the last reference and in
stress-GC frames. No ABI table or structure changes, so the ABI minor version
is unchanged; a library without this patch fails the fingerprint check.

`0023-fast-native-entry.patch` adds the ABI 1.25 callback-free native entry.
After a DONE exit whose pc=0 handle QuickJS caches, the optional
`entry_fast_grant` callback may grant a bounded budget (at most 65536) and a
backend-owned `JSJitFastEntryState`. While budget remains and the state epoch
still equals the cached entry epoch, calls of that function reuse the cached
handle without call feedback, `record_hot`, `entry_cache_epoch`,
`native_enter` or `native_exit`; QuickJS counts the executions in the state
and marks their frames `JS_JIT_FRAME_FAST_ENTRY`. A non-DONE exit still calls
`native_exit`, tagged `JS_JIT_EXIT_FAST_UNPAIRED`, and is never re-cached.
Suspension, feedback shutdown, a zero or changed epoch, or a malformed grant
all return to the full callback path. Calls that never reach native code keep
another function's still-admissible idle handle instead of evicting it. The
runtime grows by two 32-bit fields and one pointer; the backend vtable gains
one trailing member.

`0025-tier1-closures.patch` adds the Tier 1 closure helpers under ABI 1.25
(the integration's single minor bump, taken by 0023) and bumps the runtime API
to 1.10, as an append-only helper-table tail (IDs 24-28): `FCLOSURE`, `GET_VAR_REF`,
`PUT_VAR_REF`, `CLOSE_LOC` and `SET_NAME`. Each mirrors its interpreter opcode
on the validated current stack frame (`js_closure`, `*var_refs[idx]->pvalue`
with the exact TDZ `ReferenceError`, `set_value`, `close_lexical_var`,
`JS_DefineObjectName`). `PUT_VAR_REF` consumes its value slot on success and
on exception; `JSJitVarRefMode` selects the plain, checked or
checked-initialization form. Attached var refs alias the interpreter's
argument/local storage, so generated code publishes those slots before every
helper and reloads them afterwards in functions that create closures.

`0026-tier1-generic-ops.patch` adds ABI 1.25 / runtime API 1.10 helper
`GENERIC_OP` (append-only helper ID 29 after the 0025 closure tail,
`MAP_OUT_TWO_OP`; runtime API offset 240, size 248 on 64-bit targets). It executes
`push_this`, `special_object` (arguments, this function, `new.target`, home
object, variable object and null-prototype objects), `get_var_undef`,
`delete_var`, `put_var`, the `typeof` family, `to_object`, `to_propkey2`,
`in`, `instanceof` and `delete` with the interpreter's own C routines. The
operation word packs the opcode and its 8-bit immediate; atoms travel in the
right operand and are validated. Each root native entry publishes a private
stack-allocated call context (receiver, `new.target`, caller `argc`/`argv`) that
is saved and restored around the pinned entry call; `push_this` and
`special_object` reject any frame that is not that root (for example an inline
view). Mapped (sloppy) `arguments` and `import.meta` stay interpreter-only.
On a language exception every named slot is released and cleared.

`0027-tier1-exception-regions.patch` adds the Tier 1 exception entry points
under ABI 1.25 (the integration's single minor bump, taken by 0023; no
helper IDs or runtime API slots are added). `JS_JitThrowValue` and `JS_JitThrowError` raise exactly like
`OP_throw` and `OP_throw_error`. `JS_JitCatchException` replays the
interpreter's `exception:` label for the active root frame (backtrace at the
throwing PC, then catchability) and, only after proving that unwinding would
stop at the named catch-offset slot and handler PC, releases the operands
above it and stores the caught value in that slot. A backtrace that would
only populate `ctx->error_back_trace` (released unread by the catch) is not
built when building it cannot run user code (`Error.prepareStackTrace`, a
non-numeric `Error.stackTraceLimit`) or define `stack` on the caught value.
Uncatchable exceptions are returned with the frame untouched so the ordinary
native exception exit lets the interpreter unwind them. The patch also stops
hot and feedback probes for
generator, async, eval and `with` bytecode when the backend requests a
snapshot the runtime must refuse; previously every later call, async resume
and loop poll re-requested it.

`0028-tier1-iteration.patch` appends the `ITERATOR_OP` helper (helper ID 30,
after `GENERIC_OP`). It runs the interpreter's own stack effect for
`for_of_start`, `for_of_next`, `for_in_start`, `for_in_next` and
`iterator_close` on the materialized native frame, so iterator objects, next
methods and for-of catch offsets stay C-visible across user iterator code, and
an exception leaves exactly the stack the interpreter unwinder expects (which
closes the iterator with a throw completion). The versioned
`JS_JitGetIteratorAPI` table adds a leaf for `for_of_next`: it revalidates a
built-in Array values iterator, its exact built-in `next` method, a fast Array
target and an in-bounds dense index on every step, then advances the iterator
and returns a duplicated element. It performs no allocation, throw,
finalization or reentry; every other state misses without touching anything.

`0029-native-call-convention.patch` adds the P3a native-call support
functions used by pure self-recursive Tier 2 native entries. They are plain
exported functions appended to `quickjs.c`, outside the versioned helper table,
so the runtime API/helper ABI version and the bundled bindings are unchanged.
`JS_JitNativeCallBegin` proves once per native call chain that the callee's
global self reference resolves, as `OP_get_var` would in the callee realm, to a
plain data binding holding exactly the callee, and loads the stack limit and
interrupt budget into a caller-owned `JSJitNativeCallContext`.
`JS_JitNativeCallPoll` is `__js_poll_interrupts` without throwing: an
interrupt request is recorded in the new internal `JSRuntime` field
`jit_interrupt_pending` and makes the chain retry in the interpreter, whose
next `__js_poll_interrupts` delivers it without calling the handler again, so
a handler's single `true` is never lost. `JS_JitNativeCallEnd` publishes the
chain's interrupt accounting and, after stack exhaustion, records the
caller's stack pointer in `jit_native_floor`; `Begin` refuses chains strictly
below it while the interpreter retries, and the floor clears on the next
stack overflow error, on a chain at or above it, or after a refusal budget
derived from the remaining stack. `JS_JitNativeCallContextLayout` lets the
compiler verify the context layout before generating code. The new
`JSRuntime` fields are internal (the bundled bindings keep `JSRuntime`
opaque), so neither the ABI version nor the bindings change.

`0032-object-fast-paths.patch` adds the versioned object table
(`JS_JitGetObjectAPI`, part of ABI 1.25 whose minor bump 0023 made). Its leaves either complete the interpreter's exact
effect or miss without an observable effect; none throws, calls user code or
reenters the VM, so native code keeps the generic helpers as the fallback.
`literal` builds `{a: v0, ...}` (OP_object plus one OP_define_field per atom)
from the existing final hashed shape, found directly from the
`(Object.prototype, atom, JS_PROP_C_W_E)` hash chain, with non-throwing
allocation and the same allocation-time GC trigger as `JS_NewObjectFromShape`.
`retain_shape` keeps a generically built literal's final shape in the bounded
0012 shape cache. `array_method` performs the exact `get_field2` lookup of an
`Array.prototype` data property on fast arrays; `array_push` and
`array_push_method` mirror a one-argument call of the built-in
`Array.prototype.push` (stack check, fast-array path, non-throwing growth).
The patch also fixes an upstream `js_array_push` fast path that appended at
`length` when a fast array kept `count < length` after `length` grew, leaving
uninitialized element slots (a crash in the unmodified interpreter).

The build accepts only the patch names and byte digests listed in
`build_support/patch.rs`, then verifies the complete patched source manifest.
Keeping the baseline and patch separate makes
upstream QuickJS upgrades an explicit rebase instead of requiring an
unpublished submodule commit.

`0033-quickjs-ng-0.16.patch` adapts the patch set to quickjs-ng 0.16's arena
allocator, which moved every reference count (and GC type and mark) out of the
object into the allocator block header four bytes before the payload
(`js_rc()`): the inline-refcount layout now pins that negative offset, and
the JIT's code generator uses it (`REF_COUNT_OFFSET`). Shape properties follow
the hash table (`get_shape_prop()`), so the shape-retention and object
fast-path helpers address them through it, and the shape generation field sits
before the trailing hash table. The source revision in the ABI identity is
`0fdea21`. The rebase itself kept array feedback ahead of 0.16's new
`get_array_el` fast path and took upstream's fix for appending to a fast array
whose `length` grew (the same fix `0032` carried).

`0034-portable-slot-none.patch` spells `JS_JIT_SLOT_NONE` as the literal
`0xFFFFFFFFu`: MSVC's `UINT32_MAX` (`0xffffffffui32`) is not an expression
bindgen evaluates, so bindings generated on Windows lost the constant.

`0035-array-find-interrupt.patch` backports quickjs-ng #1826 (`e22ce4d`):
`js_array_find` (`find`, `findIndex`, `findLast`, `findLastIndex`) released
each iteration's element without clearing `val`, so an interrupt at the next
iteration's `js_poll_interrupts` released that element a second time. An
element only arrays held was then freed while they still held it, and the
runtime crashed later. Drop the patch when the baseline moves to a quickjs-ng
revision that contains #1826.

`0036-array-sort-merge.patch` replaces the 3-way quicksort in
`Array.prototype.sort` with a stable bottom-up merge sort (insertion sort on
runs of 8, then merges that are skipped when the two runs are already in
order). With a user comparator every comparison is a JavaScript call, so the
comparison count decides the cost: sorting 1,000,000 shuffled indices with a
comparator takes 1,508 ms instead of 1,707 ms, already sorted input 56 ms
instead of 258 ms (n - 1 comparisons), reversed input 218 ms instead of
266 ms. The merge buffer adds one temporary slot array of the element count.
Typed arrays keep using `rqsort`.

`0037-local-date-offset.patch` makes a local `Date` built from fields
(`new Date(y, m, d, ...)`, `setHours` and the other local setters) use the time
zone offset in force at the resulting instant, as ECMA-262 `UTC(t)` asks.
`set_date_fields` used the offset at the local fields read as UTC, so on DST
change days the result was off by the change (Sydney `new Date(2026, 3, 5)` at
01:00). It now takes the offsets a day before and after, keeps the candidate
instants whose own offset agrees, the earlier one for a repeated time, and the
offset before the transition for a skipped time. Drop the patch when quickjs-ng
fixes `set_date_fields` upstream.

`0038-skip-parens-of-division.patch` fixes `js_parse_skip_parens_token()`'s
speculative lookahead when `/` divides an identifier named `of`, a keyword
property name (`o.if / 2`, `o.of / 2`), or a template literal (`` `8` / 2 ``)
inside parentheses (longbridge/nsh#6350). Previously any `of` identifier became
`TOK_OF` so `/` was scanned as a regular expression, and failed lookahead scans
(`js_parse_regexp`, `js_parse_template_part`, `next_token`) left a pending
exception on the context. `of` now becomes `TOK_OF` only inside a `for (...)`
or `for await (...)` header after a left-hand-side token, property names after
`.` / `?.` normalize to `TOK_IDENT`, closed template literals normalize to
`TOK_STRING`, and speculative lookahead errors clear the pending exception.
Drop the patch when quickjs-ng fixes both `of` and pending lookahead exceptions
upstream.

`0039-float-mod-fast-path.patch` gives `OP_mod` an inline path for two Number
operands when either is a float64. Before, any float operand fell through to
`js_binary_arith_slow` (numeric conversion, tag dispatch, then `fmod`), which
apps hit as soon as an int32 product overflows, as in `((i * 7919) % 500000)`.
Integral operands below 2^53 are exact in int64, so the remainder is taken in
integer arithmetic (it equals `fmod` there, and a zero result keeps the
dividend's sign); everything else calls `fmod` as before. The result is
stored as int32 when it fits, so the arithmetic that follows stays on the int
fast paths. Sorting 1,000,000 indices with
`(a, b) => cents(b) - cents(a) || a - b` takes 890 ms instead of 1,084 ms;
`arrayops` from the ten-program suite drops from 3,030 ms to 1,602 ms.

`0040-windows-timezone-offset.patch` makes the Windows `getTimezoneOffset(time)`
return the offset in force at `time`. It returned the bias in force now for
every instant, so in a zone with daylight time a local `Date` in the other
half of the year was off by an hour (longbridge/nsh#6489). It now converts the
instant with `SystemTimeToTzSpecificLocalTimeEx` and the zone's dynamic rules
for that year, and falls back to the current bias outside the 1601..30827
range `SYSTEMTIME` can hold. Drop it when quickjs-ng fixes the `_WIN32` branch.

`0041-object-literal-shapes.patch` lets the objects a literal makes share the
shapes of their first fields, not only the finished one. Those first shapes
had no owner once the object moved on, so each `{ a, b, c, d, e, f }` cloned
the empty shape again and rehashed, extended and relinked it once per field.
Each context now keeps up to 512 transitions (shape, field, next shape) of
`OP_define_field` on plain objects whose prototype is the context's
`Object.prototype`, up to 32 fields, direct mapped by the content hash of the
shape and the field. A transition is kept only when its slot misses on the same
one twice in a row, so a literal that runs once keeps nothing and pays one
failed lookup per field. Only names written in the bytecode get in, never
computed ones. The cache owns both shapes of a transition: they are shared, so
the usual copy-on-write protects them, and the GC marks them like the context's
other shapes. Context destruction and `JS_SetClassProto` for objects release
them. A spread into an empty literal (`{ ...style, color }`) of a plain object
whose fields are all ordinary enumerable data, without indices or symbols,
takes the source's shape and copies the values instead of listing its names
and defining them one by one.

`0043-generator-prologue-captures.patch` is quickjs-ng commit 9520aeb, "Fix
use-after-free of a generator captured during its prologue". A generator object
is created only after its function's prologue has run, so the variable
references the prologue made (mapped `arguments`, closures in parameter
defaults) held no reference to the generator, and the cycle collector could
free the variables they still read. They now get that reference when the
generator object exists. Drop the patch with the next quickjs-ng update that
contains the commit.

Patches `0044` to `0061` are backports of quickjs-ng fixes made after v0.18.0,
one upstream commit each, almost all for memory errors that a script can
trigger. They apply unchanged. Drop each one with the next quickjs-ng update
that contains its commit. The scripts in `core/tests/quickjs_ng/` are upstream's
own tests.

| Patch | Commit | What went wrong before |
| --- | --- | --- |
| `0044-map-clear-iterator` | b15a5f1 | `clear()` of a Map or Set read a freed record that an iterator had kept |
| `0045-finalization-unregister` | b3f3934 | `unregister()` read a freed entry when a held value was another entry's target |
| `0046-module-value-lifetime` | c40c431 | Freeing a context during a top-level await left references to its freed modules |
| `0047-failed-module-resolution` | a71d444 | A module in an import cycle kept a pointer to one that had failed to resolve |
| `0048-regexp-delete-recompile` | 3d5cb14 | `replace()` read freed bytecode when `lastIndex` recompiled the RegExp |
| `0049-string-slice-atoms` | 16ae782 | A long substring used as a key had no terminator, so number parsing read past it |
| `0050-atom-append-in-place` | 5da8258 | `+=` changed the characters of a string that was a property name |
| `0051-async-generator-reentry` | af108c8 | A `then` getter could resume an async generator that was still running |
| `0052-async-generator-queue` | 97251ae | Requests queued behind the first on a completed async generator never settled |
| `0053-variable-slot-limit` | 1a15283 | A function out of variable slots compiled with index 65535, out of bounds |
| `0054-captured-variable-limit` | c835951 | The count of captured variables wrapped at 65536 |
| `0055-eval-closure-variable-limit` | 691775b | The count of variables visible to a direct eval wrapped at 65536 |
| `0056-eval-in-argument-scope` | 4589fdb | A direct eval in a parameter list without names indexed variable 65534 |
| `0057-length-tracking-typed-array` | 947ffe4 | The C API reported the old length of a view after its buffer was resized |
| `0058-callsite-internal-functions` | a13b615 | `CallSite.getFunction()` returned module bodies and engine closures |
| `0059-clang-asan-arena` | 011bb50 | AddressSanitizer builds with older clang missed errors in small blocks |
| `0060-new-super-call` | 01df546 | `new super()` compiled to bytecode with one value too few on the stack |
| `0061-for-await-using-sync` | 010d0fb | `for (await using …)` in a plain function left closures pointing at a dead frame |

`0052` is not a memory error; it completes `0051`, which queues more requests.
With `0046` a module value counts like any other: `JS_ReadObject` returns one
reference, and an embedder that takes the definition out of a module value has
to free the value.

Two fixes from the same period are left out because they are not memory errors:
79bfe5a, which limits an object to 2^26 - 1 properties, and 1b519fa, which lets
serialized objects refer to a RegExp.

`0062-bytecode-module-resolution.patch` makes `JS_ReadObject` resolve a module
the way compiling its source does. Reading a module already loaded what it
imports, but never marked it as resolved. The next import that failed to
resolve freed it with everything else that was not, even while the host held it
or it waited in a top-level await. A module in an import cycle could also look at
imports that had not been read yet, and kept a pointer to one that then failed
to load. The patch also turns two crashes into exceptions: evaluating, from the
module loader, a module that imports one still being loaded, and running out of
memory while reading a module. quickjs-ng has the same bugs, as of 664effe.

`0063-young-collections.patch` adds, behind `CONFIG_YOUNG_GC` (the `young-gc`
feature, off by default), collections that look for cycles among the young
objects only. The cycle collector subtracts the references that come from
inside a set of objects, and what still has references is alive. That holds for
any set: a reference from an old object is simply never subtracted, so no write
barrier is needed. Objects start in `gc_obj_list` and move to `gc_old_list` once
they outlive two young collections or a full one; two spare bits of the block
header hold the age. A young collection starts when the net number of new
objects reaches 10,000, or four times the young objects the last collection
found alive, so its walk is paid for by what it frees. When fewer than one in
eight were dead (a large structure is being built) the wait grows fourfold, up
to a million. The size threshold still starts full collections, and `JS_RunGC`
stays a full one. An object that is not part of the set can lose its last
reference while cycles are being freed; it is queued and freed before the
memory of the dead objects goes, as it can still point to them. A threshold of
`(size_t)-1` turns off both kinds.
`young-gc-stress` runs a young collection at nearly every object allocation.
Without the define the engine behaves as before.

`0064-out-of-memory-leaks.patch` frees what three operations kept when they
ran out of memory. Changing an object's prototype took a reference to the new
one before copying the object's shape, and did not give it back when the copy
failed. Assigning a property that a prototype makes on first use did not free
the value when making it failed. Making a built-in that is written in
JavaScript (`Array.fromAsync`, `Iterator.zip`, `Iterator.zipKeyed`) did not free
the functions it uses. In each case an object outlived its runtime, and
`JS_FreeRuntime` aborted the process. quickjs-ng has the same bugs, as of
v0.18.0.

`0065-slice-atoms-keep-parent.patch` changes how `0049` handles a substring
longer than 1024 bytes, which is a slice that points into its parent string.
`0049` interned a flat copy, so the string itself never became an atom: each
time a script used it as a property name again, the engine hashed all of its
characters again. Before `0049` the slice became the atom, but its parent was
never released. With this patch the slice becomes the atom and
`JS_FreeAtomStruct` releases the parent. The parent stays in memory as long as
the property name does, so the shape cache of `0012` charges its size. A string
that is already an atom of another type is still copied, with the null byte that
`0049` adds. When a quickjs-ng update brings `0049`'s commit, keep this patch.

`0066-cheaper-record-release.patch` does the work of `0044` and `0045` with
fewer steps per record. `clear()` of a Map or Set empties a record before it
frees the key and the value, so the reference of the map is enough to keep the
record until its successor is read. `FinalizationRegistry.unregister()` links
the entries it removed in one direction only. It and `register()` compare
objects and symbols as pointers, without the general SameValue.

`0067-map-key-buckets.patch` fixes the defect that quickjs-ng PR #1815 by
Gabriel Elkind (pixelpax), https://github.com/quickjs-ng/quickjs/pull/1815,
describes: the bucket of a `Map` or `Set` key was the low bits of its hash, and
a multiplication never moves anything into those. Heap pointers are 16-byte
aligned, so objects and symbols used 1 bucket in 16; the double of an integer
below 2048 has 42 zero low bits, so all of those shared one bucket.

#1815 runs the hash through a finalizer. Any such hash makes maps slower whose
keys were spread well: 1,000 daily timestamps have nearly a bucket each with the
multiplication, and a random hash gives them collisions. Choosing the hash for a
whole map from a sample of its chains was tried too. It fails for mixed keys: a
few small integers between timestamps changed the hash of all of them.

So nothing is mixed. From 16 buckets on, the zero bits are left out, and only for
the keys that lose the most buckets by them:

- A pointer is shifted by its alignment before the multiplication. Two pointers
  that share a bucket now shared one before.
- For an integer below 2 ** 16 in magnitude the multiplication starts from its
  value. Before, it started from the same bits shifted up by 21 minus the bit
  length, so such integers used 1 bucket in 32 or fewer. Two of them with the same
  sign and bit length that share a bucket now shared one before. The shifts of different bit
  lengths kept multiples of a power of two apart; above the table size every bit
  length now adds its own offset for that.
- All other keys keep their hash: larger integers, fractions, strings and BigInts.
  A BigInt or a double equal to a small integer is hashed like the integer.

A limit of 2 ** 17 or more loses for series that mix whole numbers and fractions:
`a + i / 4` with keys around 2 ** 17 has regular chains with the old hash, and
reading it was 0.81x to 0.90x. The factor of 3163 stays for small integers too.
Without it they took buckets in another order than the larger integers of the same
map, and 1,000,000 keys `1e6 + 3 * i` read at half the speed from cache misses.

The rule depends on the key and the size of the table, not on the other keys, so
an emptied map keeps its table as before. Below 16 buckets there is no change: such
a table has at most 16 records, and walking those costs no more than buckets do.

`map_find_record_slow` and `map_find_record_other` have a loop for each kind of key,
and only the rest, such as ropes, calls `js_same_value_zero`. The bucket of a new
key is computed once instead of twice in `set`, `add`, `getOrInsert` and the `Set`
operations. `map_hash_bucket` handles strings, most doubles and, below 16 buckets,
integers, short BigInts, objects and symbols inline and calls `map_hash_bucket_slow`
for the rest. With the call, maps of evenly spread fractions (`a + i / 1024`) were
0.98x to build and 0.93x in `Set.prototype.intersection`, and a map with one
integer, object or symbol took 3% to 4% more instructions on arm64, because it has
no chain to save time on. For the same reason `map_find_record_at` looks at the
first record of the bucket inline and calls `map_find_record_slow` only if that one
is another key. What needs other functions, such as comparing strings, is in
`map_find_record_other`, because saving the registers for that cost more than a
chain of one or two records. Whether a double is an integer is read from its bits,
because converting it there and back cost 3% in the same maps.

Before, small integers, objects and symbols shared a few buckets, so an absent key
of another kind nearly always met an empty one. Once they are spread it meets a
record, and reading that and the mispredicted branch cost up to 24% (a string among
2,000 objects). So the head of a bucket notes which kinds of keys were put into it,
in the low bits of its `prev` pointer, which are zero because records are aligned,
and a lookup ends at once when its own kind is not there. It takes no memory and no
instruction more than the check for an empty bucket. The bits are in `prev`, not in
`next`, because a lookup reads `next` and would have to mask it. Kinds are per bucket,
not per map, so that a few strings between objects do not switch it off.
`map_link_record` and `map_unlink_record` keep the bits; `list_del` on a `hash_link`
would lose them. With 32-bit pointers only two bits are free, and small integers
share theirs with objects.

What remains is a chain that holds both kinds: an absent daily timestamp in a map of
2,000 keys takes 13% more cycles than before if half of the keys are timestamps and
half are objects, and 10% if the other half are the integers `16 * i`. Reading the keys
of these maps takes 25% and 91% fewer. Keeping objects at the end of a chain and
ending the lookup of a number there left 4% of the 13% and nothing off the 10%, so it
is not done.

Numbers can still have long chains. When
the records of such a chain are beyond the L2 cache the short loop alone was slower
than the old one (0.83x with 40,000 keys), so `map_prefetch_next` fetches ahead by the
distance between the last two records, which is constant for evenly spaced keys.
It starts after four records: in a chain of one or two it fetched memory for
nothing, and reading 1,000,000 daily timestamps was slower.

The patch also makes a string that is still in pieces (a rope) hash like the equal
flat string: its tag and the length of every piece went into the hash, so a `Map`
did not find one by the other. Drop the hash part when the baseline moves to a
quickjs-ng release that contains #1815, unless that one measures slower.

`0068-map-seed-per-map.patch` keeps the hash seed in each map. It was read from the
running context, every context has its own, and a built-in function runs in the
context it was made in. So with two contexts in one runtime, `get` of one did not
find the keys of a `Map` of the other, `set` and `add` stored them twice, and after
`set` had grown the table, the map's own context did not find them either. A map
now copies the seed of the context that makes it, into four bytes that were padding
on 64-bit targets. quickjs-ng PR #1716, https://github.com/quickjs-ng/quickjs/pull/1716,
fixes the same defect by moving the seed to the runtime. A runtime often lives much
longer than a context, which gives a script more time to guess its seed, so this
patch does not do that. If a later baseline contains #1716, the patch is no longer
needed for correct lookups and only that difference is left to weigh.
The check for -0 in a key compares its bits: gcc compared the double before it looked
at the type of the key, which made looking up an absent string 4 instructions longer
than without the patch.
A string looked up in a bucket with one string is compared without the call that
walks a chain. On Apple silicon that call made looking up an absent string up to
19% slower than without 0067, in some positions of the code.

`0069-map-write-deleted-records.patch` makes `JS_WriteObject` leave the deleted entries
of a `Map` or `Set` out. An iterator keeps the record it stands on after the entry is
deleted. The writer put the number of live entries first and then wrote every record.
The reader then read what follows the collection from the wrong place, and when a live
entry came after the deleted one, the copy had `undefined` instead of the last.
quickjs-ng has the same bug, as of v0.18.0 and its master branch. The writer looks for a
deleted record only at keys that are `undefined`, and writes the most frequent values
without the stack check that nested ones need, so the check costs nothing. A tag is
written together with the number after it, and the size of the buffer is stored once: a
load and a store for each byte make every byte wait for the one before, and how long
depends on the code around it. Without this, writing 1,000 small objects took up to 14%
more cycles on arm64 for the same work.

The patch also writes the version, the checksum and the number of atoms at the start of
the buffer. They had a second buffer, which grew a few bytes at a time, and the value was
moved to make room for it. Only a value with atoms (property names, symbols) needs that
now. It makes up for what the checks add to a small `Map` or object with gcc on x86_64:
writing an empty `Map` took 35 instructions more than without the patch, and takes 362
instead of 2,744 now. The bytes are the same.

`0070-write-keeps-values.patch` makes `JS_WriteObject` write a consistent copy when a
getter changes the value meanwhile. Reading an element of an array can call a getter, of
the array itself or, for a hole, of `Array.prototype`, and the getter can change what is
being written. The writer now takes references to all that it still needs before it
calls one: the arrays, objects and collections around the element, the current entry,
and the objects, names and `SharedArrayBuffer`s it wrote before. After a getter ran, an
object must have the same properties as when the writer started on it, and a `Map` or
`Set` as many entries as announced; if not, the write throws a `TypeError`. Changed
values are fine. The writer throws its own errors only when it is done, because
`Error.prepareStackTrace` is script too. A value without such a getter takes no
references. Only an object can lead to a getter, so entries and properties without one
skip the bookkeeping, and array elements that need no getter are read directly. Strings
are written with one store of the buffer size as well, see `0069`: with less other work
in between, 1,000 small objects took 50% more cycles on arm64 for 30% fewer
instructions. Some helpers are not inlined, to keep the stack of each nested level small:
with clang it needs no more than before, with gcc on x86_64 176 bytes instead of 144.
Reading the value back takes 352 or more. The writer also throws when its buffer cannot
grow, where it went on with a broken one.
