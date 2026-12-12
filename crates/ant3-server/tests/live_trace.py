"""Export isolated live_harness fixtures as OTLP protobuf or send them to local Phoenix.

uv run --with opentelemetry-proto live_trace.py --output traces.pb worker queen team
"""
import argparse
import hashlib
import http.client
import json
import os
import sqlite3
from pathlib import Path

from opentelemetry.proto.collector.trace.v1.trace_service_pb2 import ExportTraceServiceRequest


def identity(text, size=8):
    return hashlib.sha256(text.encode()).digest()[:size]


def attribute(target, key, value):
    if value is None:
        return
    field = target.attributes.add(key=key).value
    if isinstance(value, int):
        field.int_value = value
    elif isinstance(value, str):
        field.string_value = value
    else:
        field.string_value = json.dumps(value, ensure_ascii=False)


def export(path, request):
    if path.name not in ('worker', 'queen', 'team'):
        raise ValueError('Expected a live_harness case directory')
    database = sqlite3.connect((path / 'ant3.db').resolve().as_uri() + '?mode=ro', uri=True)
    database.row_factory = sqlite3.Row
    root, = database.execute('SELECT id,title FROM board_tasks WHERE parent_id IS NULL')
    if root['title'] != path.name:
        raise ValueError('Unexpected fixture title')
    resource = request.resource_spans.add()
    attribute(resource.resource, 'service.name', 'ant3-harness')
    attribute(resource.resource, 'openinference.project.name', 'Ant3 Harness')
    scope = resource.scope_spans.add()
    trace = identity(root['id'], 16)

    def span(name, kind, key, parent, start, finish, incoming, outgoing, error=False):
        item = scope.spans.add(trace_id=trace, span_id=identity(key), name=name, kind=1,
                               start_time_unix_nano=start * 1000000,
                               end_time_unix_nano=max(start + 1, finish) * 1000000)
        if parent:
            item.parent_span_id = identity(parent)
        item.status.code = 2 if error else 1
        attribute(item, 'openinference.span.kind', kind)
        attribute(item, 'lmnr.span.type', {'CHAIN': 'PIPELINE', 'AGENT': 'EXECUTOR'}.get(kind, kind))
        attribute(item, 'lmnr.span.input', json.dumps(incoming, ensure_ascii=False))
        attribute(item, 'lmnr.span.output', json.dumps(outgoing, ensure_ascii=False))
        attribute(item, 'input.value', incoming)
        attribute(item, 'output.value', outgoing)
        return item

    runs = database.execute('SELECT * FROM runs ORDER BY started_at').fetchall()
    verdict = database.execute('SELECT verdict FROM board_verifications ORDER BY attempt DESC LIMIT 1').fetchone()
    result = json.loads(verdict[0]) if verdict else None
    label = f"{path.name} · {result['status']}" if result else path.name
    span(label, 'CHAIN', root['id'], None, runs[0]['started_at'], max(row['finished_at'] for row in runs),
         path.name, result or json.loads(runs[-1]['report']).get('output'))
    for run in runs:
        run_id = run['id']
        report = json.loads(run['report'])
        events = database.execute('SELECT kind,at,body FROM events WHERE subject=? ORDER BY seq', (run_id,)).fetchall()
        profile = next(json.loads(row['body']) for row in events if row['kind'] == 'execution.profile')
        session = database.execute('SELECT body FROM sessions WHERE id=?', (run['instance_id'],)).fetchone()
        history = json.loads(session[0])
        requests = [entry for entry in history['requests'] if not entry.get('purpose')]
        if len({entry['run_id'] for entry in requests}) != 1 or not requests:
            raise ValueError('Expected one Harness run per fixture instance')
        agent = span(f"{profile['preset']} · {profile['phase']}", 'AGENT', run_id, root['id'],
                     run['started_at'], run['finished_at'], profile, report.get('output'), run['state'] != 'completed')
        attribute(agent, 'ant3.usage', report.get('usage'))
        starts = {}
        for event in events:
            kind, timestamp, payload = event
            data = json.loads(payload).get('data', {})
            if kind == 'execution.model_started':
                starts['model'] = timestamp, data['round']
            elif kind == 'execution.model_completed' and 'model' in starts:
                start, number = starts.pop('model')
                record = requests[number - 1]
                model = record['model_metadata']['model']
                turns = history['turns'][record['history_start']:record['history_end']]
                public_turns = [
                    {'Assistant': {key: turn['Assistant'][key] for key in ('text', 'calls')}}
                    if 'Assistant' in turn else turn for turn in turns
                ]
                inputs = {
                    'tools': [tool['name'] for tool in record['tools']],
                    'turns': public_turns,
                }
                if number == 1:
                    inputs['system'] = record['system']
                item = span(f'{model} · {number}', 'LLM', f'{run_id}/{number}', run_id, start, timestamp,
                            inputs, data)
                attribute(item, 'llm.model_name', model)
                attribute(item, 'gen_ai.request.model', model)
                usage = history['turns'][record['history_end']]['Assistant']['usage']
                attribute(item, 'gen_ai.usage.input_tokens', usage['input'])
                attribute(item, 'gen_ai.usage.output_tokens', usage['output'])
                attribute(item, 'gen_ai.usage.cache_read_input_tokens', usage.get('cached_input'))
                attribute(item, 'ant3.system_chars', len(record['system']))
            elif kind == 'execution.tool_started':
                starts[data['id']] = timestamp
            elif kind == 'execution.tool_completed':
                call = data['call']
                output = data['output']['content']
                item = span(call['name'], 'TOOL', run_id + call['id'], run_id,
                            starts.pop(call['id'], timestamp), timestamp, call['arguments'], output,
                            bool(output.get('error') or output.get('exit_code')))
                attribute(item, 'tool.name', call['name'])
            elif kind == 'run.input_applied':
                span('follow-up', 'CHAIN', run_id + str(timestamp), run_id, timestamp, timestamp, None, json.loads(payload))
    database.close()
    print(label, trace.hex(), len(scope.spans))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directories', nargs='+', type=Path)
    parser.add_argument('--output', type=Path, help='Write an offline OTLP file instead of sending to localhost')
    args = parser.parse_args()
    request = ExportTraceServiceRequest()
    for directory in args.directories:
        export(directory, request)
    payload = request.SerializeToString()
    if args.output:
        with args.output.open('xb') as output:
            output.write(payload)
        return
    headers = {'Content-Type': 'application/x-protobuf'}
    api_key = os.environ.get('LMNR_PROJECT_API_KEY')
    if api_key:
        headers['Authorization'] = f'Bearer {api_key}'
    connection = http.client.HTTPConnection('127.0.0.1', 18000 if api_key else 16006, timeout=10)
    connection.request('POST', '/v1/traces', payload, headers)
    response = connection.getresponse()
    if not 200 <= response.status < 300:
        raise RuntimeError(response.status, response.read()[:256])
    connection.close()


if __name__ == '__main__':
    main()
