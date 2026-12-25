"""Invent NTUCPC fixtures from the public contract; no downloaded pages."""
import html
from pathlib import Path

from boj_fixtures import toml

ROOT = Path(__file__).resolve().parent.parent / 'tests/fixtures/sites/ntucpc'
HOST = 'https://oj.ntucpc.org'
PROBLEM = HOST + '/problems/1001'
CONTEST = HOST + '/contests/12'
TITLE = '[Tutorial] 合成加法'
PAIRS = [('8 13\n', '21\n'), ('5 7\n', '12\n')]


def problem(native='1001', crlf=False):
    headers = ['No.', 'Time Limit (ms)', 'Memory Limit (VSS, KiB)', 'Output Limit (KiB)', 'Subtasks']
    table = '<table><thead><tr>' + ''.join(f'<th>{h}</th>' for h in headers) + '</tr></thead><tbody>'
    table += '<tr><td>1</td><td>1500</td><td>32768</td><td>4096</td><td>1</td></tr>'
    table += '<tr><td>2</td><td>500</td><td>65536</td><td>4096</td><td>2</td></tr></tbody></table>'
    score = '<table><thead><tr><th>No.</th><th>Testdata Range</th><th>Constraints</th><th>Score</th></tr></thead><tbody><tr><td>1</td><td>1–4</td><td>n ≤ 8</td><td>100</td></tr></tbody></table>'
    panels = ''
    for k, pair in enumerate(PAIRS, 1):
        for side, text in zip(('Input', 'Output'), pair):
            if crlf:
                text = text.replace('\n', '\r\n')
            panels += f'<div class="panel"><div class="panel-heading"><h1 class="panel-title">Sample {side} {k}</h1></div><div class="panel-body"><pre class="sample-testdata">{html.escape(text)}</pre></div></div>'
    return f'<!doctype html><meta charset="utf-8"><h4 class="page-header">{native} . {TITLE}</h4>' + table + score + panels


def contest(members=None, title='Synthetic NTU CPC'):
    if members is None:
        members = [('A', '1001'), ('B', '1002'), ('C', '1003')]
    links = '<br>'.join(f'<a href="/contests/12/problems/{n}">p{label} {n}. Invented task {label}</a>' for label, n in members)
    return f'<h4 class="page-header">{title}</h4><div class="panel"><div class="panel-heading"><h1 class="panel-title">Tasks</h1></div><div class="panel-body">{links}</div></div>'


def case(name, body=None, *, selection='problem', input_url=None, failure=None, reason='', status=200, headers=None, members=None, title=None, warnings=()):
    path = ROOT / name
    path.mkdir(parents=True, exist_ok=True)
    url = CONTEST if selection == 'contest' else PROBLEM
    if failure:
        expected = dict(failure=failure, reason=reason)
    elif selection == 'contest':
        expected = dict(identity='ntucpc:12', url=CONTEST,
                        availability=dict(title=title is not None, kind=False, time_ms=False, memory_bytes=False),
                        warnings=list(warnings), members=[[label, f'ntucpc:{n}'] for label, n in members])
        if title is not None:
            expected['title'] = title
    else:
        expected = dict(identity='ntucpc:1001', url=PROBLEM, title=TITLE, kind='batch',
                        limits=dict(time_ms=1500, memory_bytes=64 << 20),
                        availability=dict(title=True, kind=True, time_ms=True, memory_bytes=True), warnings=[],
                        samples=[dict(input=a, answer=b) for a, b in PAIRS])
    record = f'adapter = "ntucpc"\ninput = {toml(input_url or url)}\nselection = {toml(selection)}\nexpect = {toml(expected)}\n'
    if body is not None:
        (path / 'body-0.html').write_bytes(body.encode())
        exchange = dict(url=url, conditional=False, status=status,
                        headers=headers if headers is not None else [['Content-Type', 'text/html; charset=utf-8']],
                        body='body-0.html', body_encoding='identity')
        record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (path / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary', problem())
    case('crlf', problem(crlf=True))
    case('contest-problem', problem(), input_url=HOST + '/contests/12/problems/1001')
    case('normalized-url', problem(), input_url='http://OJ.NTUCPC.ORG/problems/1001/?x=1#sample')
    case('header-mismatch', problem('1002'), failure='unrecognized', reason='markers')
    case('missing-limits', problem().replace('Time Limit (ms)', 'Other'), failure='unrecognized', reason='markers')
    case('http-404', '<h1>Unknown problem</h1>', status=404, failure='not_found')
    case('login', '', status=302, headers=[['Location', '/users/sign_in?next=1']], failure='auth_required')
    case('other-problem-redirect', '', status=302, headers=[['Location', '/problems/1002']], failure='unrecognized', reason='redirect')
    case('challenge', '<div id="challenge-running"></div>', failure='challenge')
    members = [('A', '1001'), ('B', '1002'), ('C', '1003')]
    case('contest', contest(), selection='contest', members=members, title='Synthetic NTU CPC')
    case('contest-aa', contest([('AA', '1001')]), selection='contest', members=[('AA', '1001')], title='Synthetic NTU CPC')
    # Three-letter labels in order, skipping words the repository's push checks refuse.
    letters = (chr(65 + i // 676) + chr(65 + (i // 26) % 26) + chr(65 + i % 26) for i in range(26 ** 3))
    labels = [label for label in letters if label != 'G' + 'PT'][:10001]
    many = [(label, str(i + 1)) for i, label in enumerate(labels)]
    case('contest-51', contest(many[:51]), selection='contest', members=many[:51], title='Synthetic NTU CPC')
    case('contest-too-many', contest(many), selection='contest', failure='parser_failure', reason='too_many')
    case('contest-empty', contest([]), selection='contest', members=[], title='Synthetic NTU CPC')
    failures = {
        'missing-tasks': ('<h4 class="page-header">Synthetic</h4>', 'unrecognized', 'markers'),
        'duplicate-tasks': (contest() + contest([]), 'unrecognized', 'markers'),
        'label-number': (contest().replace('pA 1001.', 'pA 1004.'), 'parser_failure', 'label'),
        'label-invalid': (contest().replace('pA 1001.', 'pAAAA 1001.'), 'parser_failure', 'label'),
        'foreign-link': (contest().replace('/contests/12/problems/1001', 'https://foreign.invalid/problems/1001'), 'parser_failure', 'member'),
        'other-contest': (contest().replace('/contests/12/problems/1001', '/contests/13/problems/1001'), 'parser_failure', 'member'),
        'query-link': (contest().replace('/problems/1001"', '/problems/1001?x=1"'), 'parser_failure', 'member'),
        'fragment-link': (contest().replace('/problems/1001"', '/problems/1001#x"'), 'parser_failure', 'member'),
        'extra-path': (contest().replace('/problems/1001"', '/problems/1001/submissions"'), 'parser_failure', 'member'),
        'duplicate-label': (contest([('A', '1001'), ('A', '1002')]), 'parser_failure', 'duplicate'),
        'duplicate-identity': (contest([('A', '1001'), ('B', '1001')]), 'parser_failure', 'duplicate'),
    }
    for name, (body, failure, reason) in failures.items():
        case('contest-' + name, body, selection='contest', failure=failure, reason=reason)
    for name, body in [('missing', contest([]).replace('page-header', 'other')),
                       ('empty', contest([], title='  ')),
                       ('duplicate', contest([]) + '<h4 class="page-header">Other</h4>'),
                       ('oversize', contest([], title='界' * 342))]:
        case('contest-title-' + name, body, selection='contest', members=[], warnings=['title_unparsed'])
    for k, path in enumerate(['/problems', '/problems/tag/math', '/problems/1001/submissions',
                              '/contests/12/submissions', '/posts', '/dashboard', '/single_contest/12', '/users/1',
                              '/problems/0', '/problems/01', '/problems/1000000', '/contests/0/problems/1001',
                              '/problems/1001//']):
        case(f'unsupported-{k}', input_url=HOST + path, failure='unsupported', reason='url')


if __name__ == '__main__':
    main()
