"""Synthetic HackerEarth HTML and transport cases, written from the contract."""
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parent.parent / 'tests/fixtures/sites/hackerearth'
URL = 'https://www.hackerearth.com/problem/algorithm/synthetic-sum/'
PRACTICE = 'https://www.hackerearth.com/practice/arbitrary/topic/sub/practice-problems/algorithm/synthetic-sum/'
PAIR = [('7 11\n', '18\n')]


def boxes(pairs=PAIR):
    return ''.join(f'<div><div><span>{label}</span></div><pre class="rounded whitespace-pre-wrap border">{text}</pre></div>'
                   for pair in pairs for label, text in zip(('Input', 'Output'), pair))


def page(*, title='Synthetic Sum', time='1.5 s time', memory='256 MB memory',
         prose='Add <span class=mathjax-latex>\\(a+b\\)</span>.',
         input_label='<strong>Input Format:</strong>',
         output_label='<strong>Output Format</strong>:', samples=None, examples='Examples'):
    if samples is None:
        samples = boxes()
    return ('<!doctype html><meta charset=utf-8><title>Unused browser title</title><main>'
            f'<header><h1>{title}</h1><span>{time}</span><span>{memory}</span></header>'
            '<div class="prose-sm extra prose"><p>' + prose + '</p><p>' + input_label +
            ' Two integers.</p><p>' + output_label + ' Their sum.</p></div>' +
            (f'<h2>{examples}</h2>' if examples else '') + samples +
            '<h3>Sample Explanation</h3><p>Print any valid answer. This is an interactive problem.</p>'
            '<pre class=whitespace-pre-wrap>Explanation is never a sample.</pre></main>'
            '<script>self.__next_f.push([1,"problem_data: title: Misleading payload"])</script>')


def case(name, raw=None, *, pairs=None, warnings=None, time_ms=1500, memory_bytes=256 << 20,
         title='Synthetic Sum', kind='batch', failure=None, reason='', url=URL,
         canonical=URL, wire=True, exchanges=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expect = {'failure': failure, 'reason': reason}
    else:
        pairs = PAIR if pairs is None else pairs
        assert len(set(pairs)) == len(pairs)
        expect = {'identity': 'hackerearth:synthetic-sum', 'url': canonical, 'kind': kind,
                  'limits': {k: v for k, v in [('time_ms', time_ms), ('memory_bytes', memory_bytes)] if v is not None},
                  'availability': {'title': title is not None, 'kind': True, 'time_ms': time_ms is not None, 'memory_bytes': memory_bytes is not None},
                  'warnings': warnings or [], 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
        if title is not None:
            expect['title'] = title
    record = f'adapter = "hackerearth"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        exchanges = exchanges if exchanges is not None else [(canonical, 200, [], page() if raw is None else raw)]
        for i, (request, status, headers, body) in enumerate(exchanges):
            filename = f'body-{i}.html'
            (directory / filename).write_text(body, encoding='utf-8', newline='')
            exchange = {'url': request, 'conditional': False, 'status': status,
                        'headers': [['Content-Type', 'text/html; charset=utf-8']] + headers,
                        'body': filename, 'body_encoding': 'identity'}
            record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    hops = [(URL, 307, [['Location', PRACTICE]], ''), (PRACTICE, 200, [], page())]
    case('ordinary', exchanges=hops)
    case('redirect-category-relocation', exchanges=[(URL, 307, [['Location', PRACTICE.replace('/practice/', '/relocated/')]], ''), (PRACTICE.replace('/practice/', '/relocated/'), 200, [], page())])
    case('practice-path', url=PRACTICE.replace('www.', '').replace('https:', 'http:') + '?ignored=1#examples', exchanges=hops)
    case('input-format-colon-outside', page(input_label='<strong>Input Format</strong>:', output_label='<strong>Output Format:</strong>'))
    case('input-short-colon-inside', page(input_label='<strong>Input:</strong>', output_label='<strong>Output:</strong>'))
    case('input-short-colon-outside', page(input_label='<strong>Input</strong>:', output_label='<strong>Output</strong>:'))
    case('mathjax-plain', page(prose='Add <span class=mathjax-latex>a+b</span>.'))
    case('crlf-entities', page(samples=boxes([(' 7&amp;8\r\n9&lt;10\r\n', 'answer')])), pairs=[(' 7&8\n9<10\n', 'answer\n')])
    case('two-pairs', page(samples=boxes([('2 3\n', '5\n'), ('9 4\n', '13\n')]), examples='Example'), pairs=[('2 3\n', '5\n'), ('9 4\n', '13\n')])
    case('no-examples', page(examples=''), pairs=[], warnings=['no_samples'])
    case('empty-examples', page(samples=''), pairs=[], warnings=['no_samples'])
    case('output-first', page(samples='<div>Output</div><pre class=whitespace-pre-wrap>18</pre>'), failure='parser_failure', reason='pairing')
    case('missing-output', page(samples='<div>Input</div><pre class=whitespace-pre-wrap>7 11</pre>'), failure='parser_failure', reason='pairing')
    case('missing-label', page(samples='<pre class=whitespace-pre-wrap>7 11</pre>'), failure='parser_failure', reason='pairing')
    case('two-inputs', page(samples='<div>Input</div><pre class=whitespace-pre-wrap>7</pre><div>Input</div><pre class=whitespace-pre-wrap>8</pre>'), failure='parser_failure', reason='pairing')
    case('samples-65', page(samples=boxes([(str(i), str(i+1)) for i in range(65)])), failure='parser_failure', reason='too_many_samples')
    case('samples-64', page(samples=boxes([(f'{i}\n', f'{i+1}\n') for i in range(64)])), pairs=[(f'{i}\n', f'{i+1}\n') for i in range(64)])
    approximate = URL.replace('/algorithm/', '/approximate/')
    case('approximate', url=approximate, canonical=approximate, warnings=['multiple_answers_hint'])
    case('approximate-hint-once', page(prose='Print any valid answer.'), url=approximate, canonical=approximate, warnings=['multiple_answers_hint'])
    case('interactive', page(prose='This is an interactive problem.', samples='<div>Output</div><pre class=whitespace-pre-wrap>bad pairing</pre>'), kind='interactive', pairs=[], warnings=['interactive_samples_skipped'])
    case('tolerance-hint', page(prose='The absolute error must be small.'), warnings=['tolerance_hint'])
    case('multiple-answers', page(prose='Print any valid answer.'), warnings=['multiple_answers_hint'])
    for status in (301, 302, 307, 308):
        case(f'practice-redirect-{status}', exchanges=[(URL, status, [['Location', '/practice/']], 'NEXT_REDIRECT;replace;/practice/;308')], failure='not_found')
    case('http-404', exchanges=[(URL, 404, [], 'No such problem')], failure='not_found')
    for name, target in [('login-path', '/accounts/login/'), ('login-query', '/practice/?login=1'), ('login-query-encoded', '/practice/?%6cogin=1')]:
        case(name, exchanges=[(URL, 307, [['Location', target]], '')], failure='auth_required')
    for name, target in [('different-slug', PRACTICE.replace('synthetic-sum', 'other-sum')), ('different-k', PRACTICE.replace('/algorithm/', '/approximate/')), ('different-legacy-slug', URL.replace('synthetic-sum', 'other-sum'))]:
        case(name, exchanges=[(URL, 307, [['Location', target]], '')], failure='unrecognized', reason='redirect')
    for name, path, reason in [('challenge-problem', '/challenges/competitive/c/algorithm/synthetic-sum/', 'no_parser'), ('challenge-approximate', '/challenges/competitive/c/approximate/synthetic-sum/', 'no_parser'), ('contest', '/challenges/competitive/c/', 'contest_no_parser'), ('contest-problems', '/challenge/competitive/c/problems/', 'contest_no_parser')]:
        case(name, url='https://www.hackerearth.com' + path, wire=False, failure='unsupported', reason=reason)
    for name, raw in [('missing-statement', '<main><h1>Title</h1></main>'), ('duplicate-statement', page() + '<div class="prose prose-sm">Other</div>'), ('partial-statement', page().replace('prose-sm extra prose', 'prose'))]:
        case(name, raw, failure='unrecognized', reason='markers')
    for name, raw in [('empty-title', page(title=' ')), ('long-title', page(title='x'*1025)), ('missing-title', page().replace('<h1>', '<h2>').replace('</h1>', '</h2>'))]:
        case(name, raw, title=None, warnings=['title_unparsed'])
    case('outside-main-ignored', page().replace('<main>', '<h1>Navigation</h1><span>99 s time</span><span>1 MB memory</span><main>'))
    case('statement-examples-ignored', page(prose='<h3>Examples</h3><div>Input</div><pre class=whitespace-pre-wrap>prose only</pre>', examples=''), pairs=[], warnings=['no_samples'])
    case('sample-label-words', page(samples=boxes([('Input', 'Output')])), pairs=[('Input\n', 'Output\n')])
    case('sample-nested-label-words', page(samples=boxes([('<span>Input</span>', '<span>Output</span>')])), pairs=[('Input\n', 'Output\n')])
    case('explanation-label', page().replace('<h3>Sample Explanation</h3>', '<div>Sample Explanation:</div>'))
    case('sample-explanation-words', page(samples=boxes([('Explanation', 'Sample Explanation:')])), pairs=[('Explanation\n', 'Sample Explanation:\n')])
    case('title-1024', page(title='x'*1024), title='x'*1024)
    case('challenge-page', '<div id=challenge-running></div>', failure='challenge')
    case('first-h1', page().replace('</header>', '<h1>Ignored second title</h1></header>') + '<h1>Ignored late title</h1>')
    case('seconds-sec', page(time='2 sec time'), time_ms=2000)
    for name, value in [('bad-time', '1 second time'), ('trailing-dot-time', '1. s time'), ('fractional-ms', '0.0001 s time'), ('zero-time', '0 s time'), ('overflow-time', '999999999999999999999 s time'), ('missing-time', '')]:
        case(name, page(time=value), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    for name, value in [('bad-memory', '1.5 MB memory'), ('zero-memory', '0 MB memory'), ('overflow-memory', '999999999999999999999 MB memory'), ('missing-memory', '')]:
        case(name, page(memory=value), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])
    case('duplicate-time', page().replace('</header>', '<span>2 s time</span></header>'), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    case('duplicate-memory', page().replace('</header>', '<span>512 MB memory</span></header>'), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])


if __name__ == '__main__':
    main()
