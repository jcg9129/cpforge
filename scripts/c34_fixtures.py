"""Build invented TIOJ, CodeChef and ZeroJudge fixtures, without network access."""
import html
import json
from pathlib import Path

from boj_fixtures import toml

ROOT = Path(__file__).resolve().parent.parent / 'tests/fixtures/sites'
SITES = {
    'tioj': ('tioj:1001', 'https://tioj.ck.tp.edu.tw/problems/1001', 'https://tioj.ck.tp.edu.tw/problems/1001', '/users/sign_in'),
    'codechef': ('codechef:SUMSTAR', 'https://www.codechef.com/problems/SUMSTAR', 'https://www.codechef.com/api/contests/PRACTICE/problems/SUMSTAR', '/login'),
    'zerojudge': ('zerojudge:b321', 'https://zerojudge.tw/ShowProblem?problemid=b321', 'https://zerojudge.tw/ShowProblem.api?problemid=b321', '/Login'),
}
HEADERS = ['No.', 'Time Limit (ms)', 'Memory Limit (VSS, KiB)', 'Output Limit (KiB)', 'Subtasks']


def pairs(count=1):
    return [(f'{30 + i} {70 + i}\n', f'{100 + 2*i}\n') for i in range(count)]


def panel(side, k, text):
    return (f'<div class="panel panel-default"><div class="panel-heading"><h1 class="panel-title">Sample {side} {k}</h1>'
            '<button>copy</button></div><div class="panel-body"><pre class="copy-group-code sample-testdata">'
            + html.escape(text) + '</pre></div></div>')


def tioj(samples=None, title=' Synthetic   Totals ', native='1001', rows=None):
    if samples is None:
        samples = pairs()
    if rows is None:
        rows = [(1500, 65536)]
    table = '<table><thead><tr>' + ''.join('<th>' + h + (' <a href="/about/memory">help</a>' if i == 2 else '') + '</th>' for i, h in enumerate(HEADERS)) + '</tr></thead><tbody>'
    table += ''.join(f'<tr><td>{i}</td><td>{t}</td><td>{m}</td><td>4096</td><td><span>1</span></td></tr>' for i, (t, m) in enumerate(rows)) + '</tbody></table>'
    return ('<!doctype html><meta charset="utf-8"><h4 class="page-header">\n ' + native + ' . ' + html.escape(title) + '\n</h4>' + table
            + '<div class="panel"><h1 class="panel-title">Description</h1><pre>ignored</pre></div>'
            + ''.join(panel(side, k, text) for k, pair in enumerate(samples, 1) for side, text in zip(('Input', 'Output'), pair)))


def codechef(samples=None):
    return {'status': 'success', 'problem_code': 'SUMSTAR', 'problem_name': ' Synthetic   Totals ', 'max_timelimit': '1.5',
            'problemComponents': {'body': 'Invented markdown: never parsed.', 'sampleTestCases': [dict(id=str(i), input=a, output=b, isDeleted=False) for i, (a, b) in enumerate(pairs() if samples is None else samples, 1)]}}


def zerojudge(samples=None):
    samples = pairs() if samples is None else samples
    return {'success': True, 'data': {'result': {'problemid': 'b321', 'title': ' Synthetic   Totals ', 'judgemode': 'Tolerant', 'memorylimit': 64,
            'testdataPairs': [{'timelimit': 0.5}, {'timelimit': 1.5}], 'sampleinputs': [a for a, _ in samples], 'sampleoutputs': [b for _, b in samples]}}}


def case(site, name, body, *, samples=None, warnings=(), title='Synthetic Totals', time=1500, memory=64 << 20, failure=None, reason='', status=200, headers=None, input_url=None, wire=True):
    identity, canonical, request, _ = SITES[site]
    path = ROOT / site / name
    path.mkdir(parents=True, exist_ok=True)
    samples = pairs() if samples is None else samples
    assert len(samples) == len(set(samples)), 'pairs must be distinct'
    if site == 'codechef':
        memory = None
    expected = dict(identity=identity, url=canonical, kind='batch', limits={k: v for k, v in [('time_ms', time), ('memory_bytes', memory)] if v is not None},
                    availability=dict(title=title is not None, kind=True, time_ms=time is not None, memory_bytes=memory is not None),
                    warnings=list(warnings), samples=[dict(input=a, answer=b) for a, b in samples])
    if title is not None:
        expected['title'] = title
    if failure:
        expected = dict(failure=failure, reason=reason)
    record = f'adapter = {toml(site)}\ninput = {toml(input_url or canonical)}\nselection = "problem"\nexpect = {toml(expected)}\n'
    if wire:
        if isinstance(body, dict):
            body = json.dumps(body, ensure_ascii=True)
        if isinstance(body, str):
            body = body.encode()
        filename = 'body-0.html' if site == 'tioj' else 'body-0.json'
        path.joinpath(filename).write_bytes(body)
        exchange = dict(url=request, conditional=False, status=status, headers=headers if headers is not None else [['Content-Type', 'text/html; charset=utf-8' if site == 'tioj' else 'application/json']], body=filename, body_encoding='identity')
        record += '\n[[exchange]]\n' + ''.join(f'{k} = {toml(v)}\n' for k, v in exchange.items())
    path.joinpath('case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    for site, build in [('tioj', tioj), ('codechef', codechef), ('zerojudge', zerojudge)]:
        case(site, 'ordinary', build())
        case(site, 'three-pairs', build(pairs(3)), samples=pairs(3))
        case(site, 'zero-pairs', build([]), samples=[], warnings=['no_samples'])
        case(site, 'http-404', b'{"error":true}', status=404, failure='not_found')
        for status in (200, 403):
            case(site, f'challenge-{status}', '<title>Just a moment...</title>', status=status, failure='challenge')
        case(site, 'login-redirect', '', status=302, headers=[['Location', SITES[site][3]]], failure='auth_required')
        case(site, 'foreign-redirect', '', status=302, headers=[['Location', '/other']], failure='unrecognized', reason='redirect')
        for count in (64, 65):
            case(site, f'samples-{count}', build(pairs(count)), samples=pairs(count), **(dict(failure='parser_failure', reason='too_many_samples') if count == 65 else {}))
        for name, title in [('title-empty', ''), ('title-long', 'z' * 1025)]:
            body = build()
            if site == 'tioj':
                body = tioj(title=title)
            elif site == 'codechef':
                body['problem_name'] = title
            else:
                body['data']['result']['title'] = title
            case(site, name, body, title=None, warnings=['title_unparsed'])
        for name, value in [('limits-zero', 0), ('limits-invalid', 'invalid')]:
            body = build()
            if site == 'tioj':
                body = tioj(rows=[(value, value)])
            elif site == 'codechef':
                body['max_timelimit'] = str(value)
            else:
                body['data']['result']['memorylimit'] = 0 if isinstance(value, str) else value
                body['data']['result']['testdataPairs'] = [{'timelimit': value}]
            case(site, name, body, time=None, memory=None, warnings=['limits_unparsed{time_ms}'] + ([] if site == 'codechef' else ['limits_unparsed{memory_bytes}']))
        body = build()
        if site == 'tioj':
            body = tioj(native='1002')
        elif site == 'codechef':
            body['problem_code'] = 'OTHER'
        else:
            body['data']['result']['problemid'] = 'b322'
        case(site, 'identity-mismatch', body, failure='unrecognized', reason='markers')
        raw = [('  λ\t &\u00a0x\r\nline\r', 'done\r\n'), ('', 'empty input')]
        normalized = [('  λ\t & x\nline\n', 'done\n'), ('', 'empty input\n')]
        case(site, 'canonical-bytes', build(raw), samples=normalized)
        case(site, 'empty-sides', build([('', '')]), samples=[('', '')])
    case('tioj', 'limit-maxima', tioj(rows=[(2000, 32768), (500, 131072)]), time=2000, memory=128 << 20)
    case('tioj', 'zero-limit-rows', tioj(rows=[]), time=None, memory=None, warnings=['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}'])
    case('tioj', 'invalid-time-only', tioj(rows=[('bad', 65536)]), time=None, warnings=['limits_unparsed{time_ms}'])
    case('tioj', 'invalid-memory-only', tioj(rows=[(1500, 0)]), memory=None, warnings=['limits_unparsed{memory_bytes}'])
    case('tioj', 'missing-limits-header', tioj().replace('Time Limit (ms)', 'Other'), failure='unrecognized', reason='markers')
    case('tioj', 'duplicate-limits', tioj() + '<table>' + tioj().split('<table>')[1].split('</table>')[0] + '</table>', failure='unrecognized', reason='markers')
    case('tioj', 'duplicate-title', tioj() + '<h4 class="page-header">1001 . other</h4>', failure='unrecognized', reason='markers')
    case('tioj', 'missing-title', tioj().replace('page-header', 'other'), failure='unrecognized', reason='markers')
    case('tioj', 'k-mismatch', tioj().replace('Sample Output 1', 'Sample Output 2'), failure='parser_failure', reason='pairing')
    case('tioj', 'duplicate-k', tioj() + panel('Input', 1, 'different'), failure='parser_failure', reason='pairing')
    case('tioj', 'missing-pre', tioj().replace('sample-testdata', 'other', 1), failure='parser_failure', reason='pairing')
    case('tioj', 'duplicate-pre', tioj().replace('</pre>', '</pre><pre class="sample-testdata">extra</pre>', 1), failure='parser_failure', reason='pairing')
    case('tioj', 'literal-prose', tioj([('//No Input', 'a result')]), samples=[('//No Input\n', 'a result\n')])
    d = codechef(); d['problemComponents']['sampleTestCases'].insert(0, {'isDeleted': True, 'input': 1})
    case('codechef', 'deleted-entry', d)
    for name, change in [('missing-samples', lambda d: d['problemComponents'].pop('sampleTestCases')), ('missing-components', lambda d: d.pop('problemComponents')), ('invalid-sample', lambda d: d['problemComponents']['sampleTestCases'].append({'input': 1, 'output': 'bad'}))]:
        d = codechef(); change(d)
        case('codechef', name, d, samples=[], warnings=['samples_unparsed', 'no_samples'])
    case('codechef', 'status-error-200', {'status': 'error', 'message': 'Invented missing code'}, failure='not_found')
    for name, value, expected in [('decimal-time', '2.5', 2500), ('rounded-time', '0.1235', 124), ('whole-time', '2', 2000), ('time-missing', None, None)]:
        d = codechef()
        if value is None: d.pop('max_timelimit')
        else: d['max_timelimit'] = value
        case('codechef', name, d, time=expected, warnings=[] if expected else ['limits_unparsed{time_ms}'])
    case('codechef', 'html-redirect', '', status=302, headers=[['Location', SITES['codechef'][1]]], failure='unrecognized', reason='redirect')
    case('codechef', 'contest-alias', codechef(), input_url='http://codechef.com/START999/problems/sumstar/?ignored=yes')
    for site, build, required in [('codechef', codechef, ['status', 'problem_code', 'problem_name']), ('zerojudge', zerojudge, ['problemid', 'title', 'judgemode', 'memorylimit', 'testdataPairs', 'sampleinputs', 'sampleoutputs'])]:
        for key in required:
            for variant in ('missing', 'wrong-type'):
                d = build(); obj = d if site == 'codechef' else d['data']['result']
                if variant == 'missing': obj.pop(key)
                else: obj[key] = None
                case(site, f'{variant}-{key}', d, failure='unrecognized', reason='markers')
        for name, raw in [('non-json', '<p>Invented response</p>'), ('invalid-json', '{'), ('invalid-utf8', b'\xff')]:
            case(site, name, raw, failure='unrecognized', reason='markers')
    d = zerojudge(); d['data']['result']['sampleoutputs'] = []
    case('zerojudge', 'unequal-arrays', d, failure='parser_failure', reason='pairing')
    d = zerojudge(); d['data']['result']['judgemode'] = 'Special'
    case('zerojudge', 'special', d, failure='unsupported', reason='kind')
    d = zerojudge(); d['success'] = False
    case('zerojudge', 'success-false', d, failure='unrecognized', reason='markers')
    d = zerojudge(); d['data']['result']['judgemode'] = 'Strict'
    case('zerojudge', 'strict', d)
    d = zerojudge(); d['data']['result']['memorylimit'] = -1
    case('zerojudge', 'invalid-memory-only', d, memory=None, warnings=['limits_unparsed{memory_bytes}'])
    d = zerojudge(); d['data']['result']['testdataPairs'] = [{'timelimit': 1.5}, {'timelimit': 0}]
    case('zerojudge', 'invalid-time-only', d, time=None, warnings=['limits_unparsed{time_ms}'])
    d = zerojudge(); d['data']['result']['testdataPairs'] = []
    case('zerojudge', 'empty-testdata', d, time=None, warnings=['limits_unparsed{time_ms}'])
    d = zerojudge(); d['data']['result']['testdataPairs'] = [{'timelimit': 0.1235}, {'timelimit': 0.5}]
    case('zerojudge', 'time-maxima', d, time=500)
    d = zerojudge(); d['data']['result']['testdataPairs'] = [{'timelimit': 0.0001}, {'timelimit': 1.5}]
    case('zerojudge', 'maximum-before-rounding', d)
    d = zerojudge(); d['data']['result']['testdataPairs'] = [{'timelimit': 0.1235}]
    case('zerojudge', 'rounded-time', d, time=124)
    d = zerojudge(); d['data']['result']['sampleinputs'][0] = 12
    case('zerojudge', 'non-string-sample', d, failure='unrecognized', reason='markers')
    for site, url in [('tioj', 'https://tioj.ck.tp.edu.tw/contests/1'), ('codechef', 'https://www.codechef.com/START999'), ('zerojudge', 'https://zerojudge.tw/ShowContest?contestid=1')]:
        case(site, 'contest-no-parser', '', input_url=url, wire=False, failure='unsupported', reason='contest_no_parser')


if __name__ == '__main__':
    main()
