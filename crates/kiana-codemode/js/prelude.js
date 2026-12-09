(function (bridge, toolsJson, globalsJson, storeJson, optionsJson) {
	"use strict";

	// Freeze every object reachable from the built-in globals, plus the intrinsics that are only
	// reachable from instances (iterator and generator prototypes, %TypedArray%).
	//
	// Freezing alone breaks ordinary code through the "override mistake": a data property that is
	// read-only on a prototype cannot be assigned on an instance either, so
	// this.name = "MyError" in an Error subclass would throw. Commonly overridden properties
	// become accessors whose setter defines an own property on the instance instead.
	(function lockdown() {
		const OVERRIDABLE = new Set(["constructor", "name", "message", "toString", "toLocaleString", "valueOf", "toJSON"]);
		const seen = new Set([globalThis]);
		const queue = [];
		const add = (value) => {
			if ((typeof value === "object" && value !== null) || typeof value === "function") {
				if (!seen.has(value)) {
					seen.add(value);
					queue.push(value);
				}
			}
		};

		// Accessors from an object literal have no own prototype object, unlike function expressions,
		// whose prototype.constructor would be converted again without end.
		function allowOverride(object, key, value, enumerable) {
			const { get, set } = Object.getOwnPropertyDescriptor(
				{
					get accessor() {
						return value;
					},
					set accessor(next) {
						if (this === object) {
							throw new TypeError("Cannot assign to read only property '" + String(key) + "' of a built-in");
						}
						if ((typeof this !== "object" || this === null) && typeof this !== "function") return;
						Object.defineProperty(this, key, { value: next, writable: true, enumerable: true, configurable: true });
					},
				},
				"accessor",
			);
			Object.defineProperty(object, key, { get, set, enumerable, configurable: false });
			add(get);
			add(set);
		}

		for (const key of Reflect.ownKeys(globalThis)) {
			const descriptor = Object.getOwnPropertyDescriptor(globalThis, key);
			add(descriptor.value);
			add(descriptor.get);
			add(descriptor.set);
			if ("value" in descriptor && descriptor.configurable) {
				Object.defineProperty(globalThis, key, { writable: false, configurable: false });
			}
		}
		add(Object.getPrototypeOf(function* () {}));
		add(Object.getPrototypeOf(async function () {}));
		add(Object.getPrototypeOf(async function* () {}));
		add(Object.getPrototypeOf(Int8Array));
		add(Object.getPrototypeOf([][Symbol.iterator]()));
		add(Object.getPrototypeOf(new Map()[Symbol.iterator]()));
		add(Object.getPrototypeOf(new Set()[Symbol.iterator]()));
		add(Object.getPrototypeOf(""[Symbol.iterator]()));
		add(Object.getPrototypeOf(/a/[Symbol.matchAll]("")));
		if (typeof Iterator === "function") {
			if (typeof Iterator.prototype.map === "function") add(Object.getPrototypeOf([].values().map((x) => x)));
			if (typeof Iterator.from === "function") add(Object.getPrototypeOf(Iterator.from({ next() {} })));
		}

		while (queue.length > 0) {
			const object = queue.pop();
			add(Object.getPrototypeOf(object));
			const descriptors = Object.getOwnPropertyDescriptors(object);
			for (const key of Reflect.ownKeys(descriptors)) {
				const descriptor = descriptors[key];
				if ("value" in descriptor) {
					add(descriptor.value);
					if (
						descriptor.writable &&
						descriptor.configurable &&
						(object === Object.prototype || OVERRIDABLE.has(key))
					) {
						allowOverride(object, key, descriptor.value, descriptor.enumerable);
					}
				} else {
					add(descriptor.get);
					add(descriptor.set);
				}
			}
			Object.freeze(object);
		}
	})();
	const stringify = JSON.stringify;
	const parse = JSON.parse;
	const [deterministic, outputTokens] = parse(optionsJson ?? "[]");
	const promiseThen = Promise.prototype.then;
	const asyncFunctionPrototype = Object.getPrototypeOf(async function () {});
	const ErrorCtor = Error;
	const TypeErrorCtor = TypeError;
	const RangeErrorCtor = RangeError;
	class UnawaitedPromiseError extends TypeErrorCtor {}
	const unawaitedPromiseMessage = "Cannot serialize an unawaited Promise. Await it before passing it to a tool, storing it, or returning or printing it.";
	const pending = new Map();
	let nextId = 1;
	let finished = false;
	// Thrown by exit() to unwind the script after it already reported success.
	const EXIT = Object.freeze({});

	function done(ok, payload, writes, kind = "done") {
		if (finished) return;
		finished = true;
		flushOutput();
		bridge(kind, ok, payload, writes);
	}

	function serialize(value) {
		if (value === undefined) return undefined;
		const collections = new WeakMap();
		return stringify(value, (_key, entry) => {
			if (entry instanceof Promise) {
				throw new UnawaitedPromiseError(unawaitedPromiseMessage);
			}
			const isSet = entry instanceof Set;
			if (!isSet && !(entry instanceof Map)) return entry;
			if (!collections.has(entry)) {
				// Keep Map key types and iteration order by writing an array of [key, value] pairs.
				// Reuse the arrays so JSON.stringify detects cycles through collections too.
				collections.set(entry, isSet ? [...Set.prototype.values.call(entry)] : [...Map.prototype.entries.call(entry)]);
			}
			return collections.get(entry);
		});
	}

	// QuickJS stacks list frames only. Prefix "Name: message" and drop prelude frames.
	function errorText(error) {
		const head = error.message ? error.name + ": " + error.message : String(error.name);
		const frames =
			typeof error.stack === "string"
				? error.stack.split("\n").filter((line) => line.trim() && !line.includes("codemode-prelude.js"))
				: [];
		return [head, ...frames].join("\n");
	}

	function format(value) {
		if (typeof value === "string") return value;
		if (value instanceof ErrorCtor) return errorText(value);
		try {
			const json = serialize(value);
			return json === undefined ? String(value) : json;
		} catch (error) {
			if (error instanceof UnawaitedPromiseError) return error.message;
			return String(value);
		}
	}

	// The host requires string fields. A script can set an error's name or message to anything, so
	// they are coerced, and a value whose coercion throws gets a placeholder.
	function describeError(error) {
		try {
			if (error instanceof ErrorCtor) {
				return stringify({ name: String(error.name), message: String(error.message), stack: errorText(error) });
			}
			return stringify({ message: String(format(error)) });
		} catch {
			return stringify({ message: "The script threw a value that cannot be described" });
		}
	}

	function caller(kind, name, spread) {
		return (...args) =>
			new Promise((resolve, reject) => {
				let json;
				try {
					json = serialize(spread ? args : args[0]);
				} catch (error) {
					reject(error);
					return;
				}
				const id = nextId++;
				pending.set(id, { resolve, reject });
				bridge(kind, id, name, json);
			});
	}

	const waitForHost = caller("global", "sleep");
	async function sleep(ms) {
		if (deterministic) throw new ErrorCtor("sleep() is unavailable in deterministic runs.");
		if (!Number.isFinite(ms) || ms < 0) {
			throw new RangeErrorCtor("sleep() requires a finite, non-negative delay in milliseconds.");
		}
		await waitForHost(ms);
	}

	const tools = Object.create(null);
	const registeredTools = parse(toolsJson);
	const rawNames = new Set(registeredTools.map((tool) => tool.name));
	const aliases = new Map();
	for (const { name, jsName } of registeredTools) {
		if (!aliases.has(jsName)) aliases.set(jsName, []);
		aliases.get(jsName).push(name);
	}
	// Exact names are always callable. A legacy alias is available only when unambiguous.
	const allTools = registeredTools.map(({ name, jsName, description }) => {
		const fn = caller("call", name);
		const useAlias = aliases.get(jsName).length === 1 && !rawNames.has(jsName);
		if (useAlias) tools[jsName] = fn;
		tools[name] = fn;
		return Object.freeze({ name: useAlias ? jsName : name, rawName: name, description });
	});
	Object.freeze(tools);
	Object.freeze(allTools);

	// Reading a member that does not exist throws an error that names the close matches, instead of
	// a later "not a function". `in` checks still work.
	const comparable = (name) => name.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");
	const memberPath = (label, name) => /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(name)
		? label + "." + name : label + "[" + stringify(name) + "]";
	function guard(target, label, names, hint, aliases) {
		return new Proxy(target, {
			get(object, property, receiver) {
				if (typeof property !== "string" || property in object) {
					return Reflect.get(object, property, receiver);
				}
				const matchingAlias = aliases?.get(property);
				if (matchingAlias?.length > 1) {
					throw new TypeErrorCtor(memberPath(label, property) + " matches multiple tools. Use an exact name from ALL_TOOLS, such as " + matchingAlias.slice(0, 5).map((name) => memberPath(label, name)).join(", ") + ".");
				}
				if (property in Object.prototype || property === "then" || property === "toJSON") return undefined;
				const wanted = comparable(property);
				const exact = names.filter((name) => comparable(name) === wanted);
				const close = exact.length > 0 ? exact : names.filter((name) => wanted && (comparable(name).includes(wanted) || wanted.includes(comparable(name))));
				let message = memberPath(label, property) + " does not exist.";
				if (close.length > 0) message += " Did you mean " + close.slice(0, 5).map((name) => memberPath(label, name)).join(", ") + "?";
				else if (names.length <= 20) message += " Available: " + names.join(", ") + ".";
				if (hint) message += " " + hint;
				message += ' Check for a member with "' + property + '" in ' + label + ".";
				throw new TypeErrorCtor(message);
			},
		});
	}
	const toolsProxy = guard(
		tools,
		"tools",
		allTools.map((tool) => tool.name),
		"Use ALL_TOOLS to see the available tool names.",
		aliases,
	);

	const namespaces = new Map();
	for (const { name, spread } of parse(globalsJson)) {
		const fn = caller("global", name, spread);
		const dot = name.indexOf(".");
		if (dot === -1) {
			Object.defineProperty(globalThis, name, { value: fn, enumerable: true });
			continue;
		}
		const namespace = name.slice(0, dot);
		if (!namespaces.has(namespace)) namespaces.set(namespace, Object.create(null));
		namespaces.get(namespace)[name.slice(dot + 1)] = fn;
	}
	for (const [namespace, members] of namespaces) {
		Object.freeze(members);
		const value = guard(members, namespace, Object.keys(members));
		Object.defineProperty(globalThis, namespace, { value, enumerable: true });
	}

	// key -> JSON text. Sizes count key and JSON characters.
	const stored = new Map(Object.entries(parse(storeJson)));
	const writes = new Map();
	let storedChars = 0;
	for (const [key, json] of stored) storedChars += key.length + json.length;

	const STORE_HINT =
		"store() is for small state such as IDs or summaries. Show images with image(), keep large data in variables, or write it to a file with a tool.";

	function checkKey(name, key) {
		if (typeof key !== "string") throw new TypeError(name + "() key must be a string");
	}

	function store(key, value) {
		checkKey("store", key);
		const previous = stored.has(key) ? key.length + stored.get(key).length : 0;
		if (value === undefined) {
			stored.delete(key);
			storedChars -= previous;
			writes.set(key, undefined);
			return;
		}
		let json;
		try {
			json = serialize(value);
		} catch (error) {
			throw new TypeError("store(" + stringify(key) + ") value is not JSON-serializable: " + format(error));
		}
		if (json === undefined) {
			throw new TypeError("store(" + stringify(key) + ") value is not JSON-serializable");
		}
		if (json.length > 262144) {
			throw new RangeError(
				"store(" + stringify(key) + ") value has " + json.length + " characters of JSON, more than the limit of 262144. " +
					STORE_HINT,
			);
		}
		const next = storedChars - previous + key.length + json.length;
		if (next > 1048576) {
			throw new RangeError(
				"store is full: stored values would exceed 1048576 characters of JSON. Delete keys with store(key, undefined). " +
					STORE_HINT,
			);
		}
		stored.set(key, json);
		storedChars = next;
		writes.set(key, json);
	}

	function load(key) {
		checkKey("load", key);
		const json = stored.get(key);
		return json === undefined ? undefined : parse(json);
	}

	function serializeWrites() {
		const entries = [];
		for (const [key, json] of writes) entries.push(json === undefined ? [key] : [key, json]);
		return stringify(entries);
	}

	Object.defineProperty(globalThis, "store", { value: store, enumerable: true });
	Object.defineProperty(globalThis, "load", { value: load, enumerable: true });

	const outputMarker = "[Script output truncated: middle omitted to fit the output budget.]";
	const MAX_OUTPUT_CHARS = 16777216;
	const MAX_OUTPUT_ITEMS = 100000;
	const configuredChars = outputTokens == null ? MAX_OUTPUT_CHARS : Math.min(MAX_OUTPUT_CHARS, outputTokens * 4);
	const truncatedChars = Math.min(configuredChars, MAX_OUTPUT_CHARS - outputMarker.length);
	const headCharLimit = Math.floor(truncatedChars / 2);
	const headItemLimit = Math.floor((MAX_OUTPUT_ITEMS - 1) / 2);
	const outputTail = new Map();
	let nextOutputId = 0;
	let headChars = 0;
	let headItems = 0;
	let tailChars = 0;
	let tailStarted = false;
	let outputTruncated = false;

	function sendHead(kind, data, mimeType) {
		headChars += data.length;
		headItems++;
		bridge("output", kind, data, mimeType);
	}

	// Don't cut a UTF-16 surrogate pair, or an intact character would become U+FFFD at the bridge.
	function splitSurrogate(data, index) {
		const before = data.charCodeAt(index - 1);
		const after = data.charCodeAt(index);
		return before >= 0xd800 && before <= 0xdbff && after >= 0xdc00 && after <= 0xdfff;
	}

	function fillOutputHead() {
		for (const [id, item] of outputTail) {
			if (headItems >= headItemLimit) break;
			let take = Math.min(headCharLimit - headChars, item.data.length);
			if (take < item.data.length && item.kind === "image") break;
			if (splitSurrogate(item.data, take)) take--;
			if (take === 0 && item.data.length !== 0) break;
			sendHead(item.kind, item.data.slice(0, take), item.mimeType);
			tailChars -= take;
			if (take === item.data.length) {
				outputTail.delete(id);
			} else {
				item.data = item.data.slice(take);
				break;
			}
		}
	}

	function trimOutputTail() {
		const charLimit = truncatedChars - headChars;
		const itemLimit = MAX_OUTPUT_ITEMS - 1 - headItems;
		while (tailChars > charLimit || outputTail.size > itemLimit) {
			const [id, item] = outputTail.entries().next().value;
			let omit = tailChars - charLimit;
			if (outputTail.size <= itemLimit && item.kind !== "image" && omit < item.data.length) {
				if (splitSurrogate(item.data, omit)) omit++;
				item.data = item.data.slice(omit);
				tailChars -= omit;
			} else {
				outputTail.delete(id);
				tailChars -= item.data.length;
			}
		}
	}

	function output(kind, data, mimeType) {
		if (finished) return;
		if (!tailStarted && headChars + data.length <= headCharLimit && headItems < headItemLimit) {
			sendHead(kind, data, mimeType);
			return;
		}

		// Stream the head, then keep a bounded tail. Only after overflow is it necessary to
		// discard output. Images stay whole, since a clipped base64 item is unusable.
		tailStarted = true;
		tailChars += data.length;
		outputTail.set(nextOutputId++, { kind, data, mimeType });
		if (!outputTruncated && (headChars + tailChars > configuredChars || headItems + outputTail.size > MAX_OUTPUT_ITEMS)) {
			outputTruncated = true;
			fillOutputHead();
		}
		if (outputTruncated) trimOutputTail();
	}

	function flushOutput() {
		if (outputTruncated) bridge("output", "text", outputMarker);
		for (const { kind, data, mimeType } of outputTail.values()) {
			bridge("output", kind, data, mimeType);
		}
		outputTail.clear();
	}

	// Primitives become their string form, everything else JSON.
	function outputText(value) {
		if (value === undefined || value === null || typeof value !== "object" && typeof value !== "function") {
			return String(value);
		}
		const json = serialize(value);
		return json === undefined ? String(value) : json;
	}

	function text(value) {
		let rendered;
		try {
			rendered = outputText(value);
		} catch (error) {
			throw new TypeErrorCtor(error instanceof ErrorCtor ? error.message : String(error));
		}
		output("text", rendered);
	}

	function imageUrl(value) {
		if (typeof value === "string") return value;
		if (typeof value !== "object" || value === null || Array.isArray(value)) {
			throw new TypeErrorCtor("image expects a non-empty image URL string, an object with image_url, or an image block { type: \"image\", data, mimeType }");
		}
		if (value.image_url !== undefined) {
			if (typeof value.image_url !== "string") throw new TypeErrorCtor("image expects a non-empty image URL string, an object with image_url, or an image block { type: \"image\", data, mimeType }");
			return value.image_url;
		}
		if (typeof value.type !== "string") throw new TypeErrorCtor("image expects a non-empty image URL string, an object with image_url, or an image block { type: \"image\", data, mimeType }");
		if (value.type !== "image") {
			throw new TypeErrorCtor('image only accepts image blocks, got "' + value.type + '"');
		}
		if (typeof value.data !== "string" || value.data === "") throw new TypeErrorCtor("image expected image block data");
		if (value.data.toLowerCase().startsWith("data:")) return value.data;
		return "data:;base64," + value.data;
	}

	// Base64 of the signatures of the formats providers accept inline (PNG, JPEG except
	// JPEG-LS, GIF, "RIFF....WEBP"). Signatures start at byte 0, so their encodings are prefixes.
	const IMAGE_SIGNATURES = [
		["image/png", /^iVBORw0KGg/],
		["image/jpeg", /^[/]9j[/](?!9)/],
		["image/gif", /^R0lGOD[dl]h/],
		["image/webp", /^UklG.{8}RUJQ/],
	];

	function image(value) {
		const url = imageUrl(value);
		if (url === "") throw new TypeErrorCtor("image expects a non-empty image URL string, an object with image_url, or an image block { type: \"image\", data, mimeType }");
		const colon = url.indexOf(":");
		const scheme = colon === -1 ? "" : url.slice(0, colon).toLowerCase();
		if (scheme === "http" || scheme === "https") {
			throw new TypeErrorCtor("remote image URLs are not supported in tool outputs. Pass a base64 data URI instead");
		}
		const comma = url.indexOf(",");
		const header = comma === -1 ? [] : url.slice(colon + 1, comma).split(";");
		if (scheme !== "data" || comma === -1 || header.slice(1).every((part) => part.toLowerCase() !== "base64")) {
			throw new TypeErrorCtor("invalid image output. Pass a base64 data URI instead");
		}
		// Providers reject the whole request on a bad image, and a persisted image block would be
		// resent on every later turn. Line breaks from wrapped base64 are dropped. The declared type
		// is ignored in favor of the detected one, as providers also reject mismatches.
		const data = url.slice(comma + 1).replace(/\s+/g, "");
		if (data.length % 4 !== 0 || !/^[A-Za-z0-9+/]+={0,2}$/.test(data)) {
			throw new TypeErrorCtor("invalid image output. The image data is not valid base64 (truncated or corrupted?)");
		}
		const head = data.slice(0, 16);
		const signature = IMAGE_SIGNATURES.find(([, pattern]) => pattern.test(head));
		if (!signature) {
			throw new TypeErrorCtor("invalid image output. The image data is not a PNG, JPEG, GIF, or WebP image");
		}
		output("image", data, signature[0]);
	}

	function exit() {
		let writesJson;
		try {
			writesJson = serializeWrites();
		} catch (error) {
			done(false, describeError(error), undefined, "exit");
			throw EXIT;
		}
		done(true, undefined, writesJson, "exit");
		throw EXIT;
	}

	const console = {};
	for (const level of ["log", "info", "warn", "error", "debug"]) {
		console[level] = (...args) => {
			output("console", args.map(format).join(" "));
		};
	}
	Object.freeze(console);

	Object.defineProperty(globalThis, "tools", { value: toolsProxy, enumerable: true });
	Object.defineProperty(globalThis, "ALL_TOOLS", { value: allTools, enumerable: true });
	Object.defineProperty(globalThis, "console", { value: console, enumerable: true });
	Object.defineProperty(globalThis, "text", { value: text, enumerable: true });
	Object.defineProperty(globalThis, "image", { value: image, enumerable: true });
	Object.defineProperty(globalThis, "exit", { value: exit, enumerable: true });
	Object.defineProperty(globalThis, "sleep", { value: sleep, enumerable: true });

	// Check the raw return before async resolution, which still adopts other thenable values.
	async function runSync(fn) {
		const value = fn(toolsProxy, console);
		if (value instanceof Promise) throw new UnawaitedPromiseError(unawaitedPromiseMessage);
		return value;
	}

	return {
		describeRejection(reason) {
			// Keep warning generation bounded and avoid user-defined getters or coercion.
			if (typeof reason === "string") return reason.slice(0, 1024);
			if (ErrorCtor.isError(reason)) {
				const message = Object.getOwnPropertyDescriptor(reason, "message")?.value;
				return typeof message === "string" ? message.slice(0, 1024) : "an Error";
			}
			if (reason === null || reason === undefined || typeof reason === "boolean" || typeof reason === "number") {
				return String(reason);
			}
			return "a value of type " + typeof reason;
		},
		settle(id, ok, payload, propertiesJson) {
			const entry = pending.get(id);
			if (!entry) return;
			pending.delete(id);
			if (!ok) {
				const error = new ErrorCtor(payload);
				if (propertiesJson !== undefined) {
					const properties = parse(propertiesJson);
					for (const key of Object.keys(properties)) {
						if (key === "name" || key === "message" || key === "stack") continue;
						Object.defineProperty(error, key, { value: properties[key], writable: true, enumerable: true, configurable: true });
					}
				}
				entry.reject(error);
				return;
			}
			let value;
			try {
				value = payload === undefined ? undefined : parse(payload);
			} catch (error) {
				entry.reject(error);
				return;
			}
			entry.resolve(value);
		},
		run(fn) {
			const synchronous = Object.getPrototypeOf(fn) !== asyncFunctionPrototype;
			let promise;
			try {
				promise = synchronous ? runSync(fn) : fn(toolsProxy, console);
			} catch (error) {
				done(false, describeError(error));
				return;
			}
			promiseThen.call(
				promise,
				(value) => {
					let json;
					try {
						json = serialize(value);
					} catch (error) {
						done(false, describeError(error));
						return;
					}
					done(true, json, serializeWrites());
				},
				(error) => {
					done(false, describeError(error));
				},
			);
		},
		stalled() {
			if (finished || pending.size > 0) return false;
			done(
				false,
				stringify({
					name: "Error",
					message:
						"The script is waiting on a promise that can never settle. Await tool calls or sleep() explicitly and check that any promise you create always resolves or rejects.",
				}),
			);
			return true;
		},
	};
})
