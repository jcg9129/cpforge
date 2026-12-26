"""Synthetic MatCom edge cases only; real hand-saved pages remain private."""
from html import escape
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parents[1] / 'tests/fixtures/sites/matcom'
HOST = 'https://matcomgrader.com'
URL = HOST + '/problem/17/synthetic-edge/'
CONTEST = HOST + '/contest/problems/31'
TITLE = 'Synthetic Edge λ'


def page(tooltip='Python 3 (2.5 s, 128 MiB)<br>Java (4 s, 256 MB)', title='AB - ' + TITLE,
         output=True, tests=True):
    # Copy buttons, overflow decoration and rendered MathJax must not affect data.
    sample = ('<div id="tests"><div class="sample-test"><div class="input">'
              '<button onclick="copy(999)">Copy</button><div class="pre">'
              '<span class="text"> 7 &amp; λ\r\n\t8  </span>'
              '<span class="overflow-message">decoration</span></div></div>')
    if output:
        sample += '<div class="output"><div class="pre"><span class="text">&lt;ok&gt;  </span></div></div>'
    sample += '</div></div>'
    return f'''<!doctype html><meta charset="utf-8"><main>
<h3 class="title">{escape(title)}</h3>
<h5>Time &amp; Memory limits <a data-toggle="tooltip" title="{escape(tooltip, quote=True)}">?</a></h5>
<div id="body"><p>Read λ and print it.</p>
<span class="MathJax_Preview">absolute error</span><span class="MathJax">any valid answer</span>
<script type="math/tex">n &lt; 10</script></div>
<div id="input">One value.</div><div id="output">Print the value.</div>
<div id="hints">Use <script type="math/tex">n</script>.</div>
{sample if tests else ''}
</main>'''


def task_list(rows=(('B', 90, 'higher-id'), ('A', 17, 'synthetic-edge')), foreign=False):
    tasks = ''.join(f'<tr><th><a href="/problem/{number}/{slug}/">{label}</a></th>'
                    f'<td><a href="{("https://other.invalid/problem/17/foreign/" if foreign and i == 0 else f"/problem/{number}/{slug}/")}">Task {number}</a></td>'
                    f'<td><a href="/status/">0</a></td><td><a href="/submit/{number}/">Submit</a></td></tr>'
                    for i, (label, number, slug) in enumerate(rows))
    return f'''<!doctype html><meta charset="utf-8"><aside><h3><a href="/contest/problems/31">Synthetic Contest λ</a></h3></aside>
<table><thead><tr><th></th><th>Problem</th><th>Solved</th><th>Submit</th></tr></thead><tbody>{tasks}</tbody></table>'''


def problem_expect(url=URL, limits=None, warnings=()):
    limits = dict(time_ms=2500, memory_bytes=128 << 20) if limits is None else limits
    return dict(identity='matcom:17', url=url, title=TITLE, kind='batch', limits=limits,
                availability=dict(title=True, kind=True, time_ms='time_ms' in limits,
                                  memory_bytes='memory_bytes' in limits), warnings=list(warnings),
                samples=[dict(input=' 7 & λ\n\t8  \n', answer='<ok>  \n')])


def contest_expect():
    return dict(identity='matcom:31', url=CONTEST, title='Synthetic Contest λ',
                availability=dict(title=True, kind=False, time_ms=False, memory_bytes=False),
                warnings=[], members=[['B', 'matcom:90'], ['A', 'matcom:17']])


def case(name, body='', *, expect=None, url=URL, request=None, selection='problem',
         wire=True, status=200, headers=()):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    record = dict(adapter='matcom', input=url, selection=selection,
                  expect=problem_expect() if expect is None else expect)
    text = ''.join(f'{key} = {toml(value)}\n' for key, value in record.items())
    if wire:
        (directory / 'body-0.html').write_text(body, encoding='utf-8', newline='')
        exchange = dict(url=request or (CONTEST if selection == 'contest' else URL),
                        conditional=False, status=status,
                        headers=[['Content-Type', 'text/html; charset=utf-8']] + list(headers),
                        body='body-0.html', body_encoding='identity')
        text += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(text, encoding='utf-8', newline='\n')


def main():
    case('no-gpp', page())
    case('empty-tooltip', page(tooltip=''), expect=problem_expect(limits={}))
    case('malformed-selected', page(tooltip='Python (2 s, 128 MiB)<br>g++17 (fast, lots)'),
         expect=problem_expect(limits={}, warnings=['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}']))
    case('title-no-prefix', page(title=TITLE))
    case('missing-output', page(output=False), expect=dict(failure='parser_failure', reason='pairing'))
    case('missing-tests', page(tests=False), expect=dict(failure='unrecognized', reason='markers'))
    default = HOST + '/problem/17/problem/'
    case('no-slug', page(), url=HOST + '/problem/17/', request=default, expect=problem_expect(url=default))
    wrong = HOST + '/problem/17/wrong-slug/'
    case('wrong-slug', page(), url='http://www.matcomgrader.com/problem/17/wrong-slug?x=1#sample',
         request=wrong, expect=problem_expect(url=wrong))
    case('bare-identity', page(), url='matcom:17', request=default, expect=problem_expect(url=default))
    case('contest-order', task_list(), url=CONTEST, selection='contest', expect=contest_expect())
    for alias in ['overview', 'standing']:
        case('contest-' + alias, task_list(), url=HOST + '/contest/' + alias + '/31/',
             selection='contest', expect=contest_expect())
    for name, body, reason in [
        ('bad-label', task_list(rows=(('a', 90, 'higher-id'),)), 'label'),
        ('foreign', task_list(foreign=True), 'member'),
        ('duplicate', task_list(rows=(('B', 17, 'first'), ('A', 17, 'second'))), 'duplicate'),
    ]:
        case('contest-' + name, body, url=CONTEST, selection='contest',
             expect=dict(failure='parser_failure', reason=reason))
    case('http-404', 'Not Found', status=404, expect=dict(failure='not_found', reason=''))
    for index, path in enumerate(['/accounts/login/?next=/problem/17/', '/login/']):
        case(f'login-redirect-{index + 1}', status=302, headers=[['Location', path]],
             expect=dict(failure='auth_required', reason=''))
    for index, path in enumerate(['/submit/17/', '/contests/', '/users/one/', '/status/',
                                  '/problem/0/x/', '/problem/01/x/', '/problem/10000000/x/',
                                  '/problem/17/Bad/', '/problem/17/a--b/', '/contest/problems/0']):
        case(f'unsupported-{index + 1}', url=HOST + path, wire=False,
             expect=dict(failure='unsupported', reason='url'))


if __name__ == '__main__':
    main()
