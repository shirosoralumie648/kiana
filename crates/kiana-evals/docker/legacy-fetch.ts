// Some retired harness versions explicitly disable models.json. Redirect only their selected
// model's fetch endpoint to the same broker, using public routing metadata and no credential.
const upstream = process.env.KIANA_EVAL_LEGACY_UPSTREAM;
const broker = process.env.KIANA_EVAL_LEGACY_BROKER;
if (upstream && broker) {
	const fetchOriginal = globalThis.fetch;
	globalThis.fetch = async (input, init) => {
		const request = new Request(input, init);
		if (request.url !== upstream || request.method !== "POST") return fetchOriginal(request);
		return fetchOriginal(broker, {
			method: request.method,
			headers: request.headers,
			body: await request.arrayBuffer(),
			signal: request.signal,
			redirect: "error",
		});
	};
}
