(() => {
    const Buffer = ArrayBuffer;
    const Bytes = Uint8Array;
    const isView = Buffer.isView;
    const getter = Object.getOwnPropertyDescriptor;
    const typedArray = Object.getPrototypeOf(Bytes.prototype);
    const bindGetter = (proto, key) => Function.call.bind(getter(proto, key).get);
    const bufferLength = bindGetter(Buffer.prototype, "byteLength");
    const typedBuffer = bindGetter(typedArray, "buffer");
    const typedOffset = bindGetter(typedArray, "byteOffset");
    const typedLength = bindGetter(typedArray, "byteLength");
    const viewBuffer = bindGetter(DataView.prototype, "buffer");
    const viewOffset = bindGetter(DataView.prototype, "byteOffset");
    const viewLength = bindGetter(DataView.prototype, "byteLength");
    const OriginalError = Error;
    const OriginalRangeError = RangeError;

    return Object.freeze({
        bytes(value, maxBytes) {
            let buffer = value;
            let offset = 0;
            let length;
            if (isView(value)) {
                try {
                    buffer = typedBuffer(value);
                } catch {
                    buffer = viewBuffer(value);
                    offset = viewOffset(value);
                    length = viewLength(value);
                }
                if (length === undefined) {
                    offset = typedOffset(value);
                    length = typedLength(value);
                }
            } else {
                length = bufferLength(value);
            }
            if (length > maxBytes) {
                throw new OriginalRangeError("WebAssembly bytecode exceeds 16 MiB");
            }
            return new Bytes(buffer, offset, length);
        },
        promisify(operation) {
            return async (...args) => operation(...args);
        },
        memory(getBuffer, grow) {
            return {
                get buffer() { return getBuffer(); },
                grow,
            };
        },
        global(getValue, setValue) {
            return {
                get value() { return getValue(); },
                set value(v) { setValue(v); },
            };
        },
        table(length) {
            return {
                length,
                get() { return undefined; },
                set() {},
                grow() { return length; },
            };
        },
        Memory: class Memory {
            constructor(_descriptor) {
                const error = new OriginalError("WebAssembly.Memory: standalone memories are not supported");
                error.name = "LinkError";
                throw error;
            }
        },
    });
})()
