"""Synthetic HackerRank edge cases, written from the adapter contract."""
import json
from pathlib import Path
from urllib.parse import quote
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parents[1] / 'tests/fixtures/sites/hackerrank'
URL = 'https://www.hackerrank.com/challenges/synthetic-table/problem'
PAIR = [('red blue\n7\n', 'done  \n')]


def boxes(pairs, pygments=False):
    parts = ['<pre>Statement example, never a sample.</pre>']
    for number, pair in enumerate(pairs):
        for side, text in zip(('input', 'output'), pair):
            pre = f'<pre><code>{text}</code></pre>'
            if pygments:
                pre = f'<div class="highlight"><pre><span>{text}</span></pre></div>'
            parts.append(f'<div class="challenge_sample_{side}"><h3>Sample {side.title()} {number}</h3><div>{pre}</div></div>')
    return ''.join(parts)


def page(body=None, slug='synthetic-table'):
    detail = {'name': 'Synthetic Table', 'kind': 'code', 'checker_program': None,
              'problem_statement': 'Read $x$ and print it.', 'input_format': ' ',
              'output_format': '<p>Print the result.</p>', 'constraints': '$x &gt; 0$',
              'body_html': boxes(PAIR) if body is None else body}
    data = {'community': {'challenges': {'challenge': {f'master/{slug}': {'detail': detail}}}}}
    return '<!doctype html><meta charset=utf-8><script id="initialData">' + quote(json.dumps(data, ensure_ascii=False), safe='') + '</script>'


def case(name, raw=None, *, pairs=PAIR, warnings=(), failure=None, reason='',
         url=URL, selection='problem', wire=True, status=200, headers=()):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expect = {'failure': failure, 'reason': reason}
    else:
        expect = {'identity': 'hackerrank:synthetic-table', 'url': URL,
                  'title': 'Synthetic Table', 'kind': 'batch', 'limits': {},
                  'availability': {'title': True, 'kind': True, 'time_ms': False, 'memory_bytes': False},
                  'warnings': list(warnings), 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
    record = f'adapter = "hackerrank"\ninput = {toml(url)}\nselection = {toml(selection)}\nexpect = {toml(expect)}\n'
    if wire:
        (directory / 'body-0.html').write_text(page() if raw is None else raw, encoding='utf-8', newline='')
        exchange = {'url': URL, 'conditional': False, 'status': status,
                    'headers': [['Content-Type', 'text/html; charset=utf-8']] + list(headers),
                    'body': 'body-0.html', 'body_encoding': 'identity'}
        record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('stdin-function', page(boxes([('STDIN     Function\n-----     --------\nred blue  value = red blue\n7         count = 7', 'done  ')])))
    case('assignment-input', page(boxes([('a = 2\nword = red blue', '2')])), pairs=[], warnings=['samples_unparsed', 'no_samples'])
    case('pygments-pre', page(boxes([('a &amp; b  \r\n', '&lt;ok&gt;')], pygments=True)), pairs=[('a & b  \n', '<ok>\n')])
    case('two-numbered-samples', page(boxes([('1 2', '3'), ('4 5', '9')])), pairs=[('1 2\n', '3\n'), ('4 5\n', '9\n')])
    case('missing-initial-data', '<h1>No embedded data</h1>', failure='unrecognized', reason='markers')
    case('invalid-json', '<script id="initialData">%7Bbad</script>', failure='unrecognized', reason='markers')
    case('other-slug', page(slug='another-slug'), failure='unrecognized', reason='markers')
    case('not-found-page', '<meta property="og:url" content="/404"><div class="pagenotfound-page"></div><script id="initialData">' + quote(json.dumps({'community': {'challenges': {'challenge': {}}}}), safe='') + '</script>', failure='not_found')
    case('http-404', '', status=404, failure='not_found')
    for name, target in [('auth-login', '/auth/login'), ('login', '/login')]:
        case(name, '', status=302, headers=[['Location', target]], failure='auth_required')
    case('contest-challenge', url='https://hackerrank.com/contests/week-1/challenges/synthetic-table/problem', wire=False, failure='unsupported', reason='no_parser')
    for name, path in [('contest', '/contests/week-1'), ('contest-list', '/contests/week-1/challenges')]:
        case(name, url='https://hackerrank.com' + path, selection='contest', wire=False, failure='unsupported', reason='contest_no_parser')


if __name__ == '__main__':
    main()
