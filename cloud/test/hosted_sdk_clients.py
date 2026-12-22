"""Exercise released Python SDKs against the loopback Worker only."""
import sys
from urllib.parse import urlsplit

from anthropic import Anthropic
from google import genai
from google.genai import types
from openai import OpenAI

origin = sys.argv[1]
url = urlsplit(origin)
if url.scheme != 'http' or url.hostname != '127.0.0.1' or not url.port or origin != f'http://127.0.0.1:{url.port}':
    raise ValueError('Local integration origin required')
key = sys.stdin.read()
turn = [{'role': 'user', 'content': 'fixture'}]
with OpenAI(api_key=key, base_url=origin + '/v1', max_retries=0) as client:
    assert client.chat.completions.create(model='sky-chat', messages=turn).choices[0].message.content == 'hello'
    assert client.responses.create(model='sky-responses', input='fixture').output_text == 'Kiana Responses 成功'
with Anthropic(api_key=key, base_url=origin, max_retries=0) as client:
    assert client.messages.create(model='sky-msg', messages=turn, max_tokens=64).content[0].text == 'hello'
with genai.Client(api_key=key, http_options=types.HttpOptions(base_url=origin, api_version='v1beta')) as client:
    assert client.models.generate_content(model='sky-gemini', contents='fixture').text == 'Kiana Gemini 成功'
