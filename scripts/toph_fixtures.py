"""Synthetic Toph edge cases only; real problem and contest pages stay private."""
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parents[1] / 'tests/fixtures/sites/toph'
URL = 'https://toph.co/p/synthetic-edge'
CONTEST = 'https://toph.co/problems/contests/synthetic-contest'
TITLE = 'Synthetic Edge'


def page(cpu='3 s', memory='512MB', output_id='1'):
    # Deliberately unclosed p elements exercise the shared HTML5 tree builder.
    return f'''<!doctype html><meta charset="utf-8">
<div class="artifact__caption"><h1>{TITLE}</h1></div>
<div class="pview"><span class="pview__limit">CPU {cpu}</span>
<span class="pview__limit">Memory {memory}</span>
<div id="mdlFactors">CPU 999s Memory 999 GB</div>
<p>Read the value λ.
<h3 class="pview__sectionhead">Input</h3><p>One integer.
<h3 class="pview__sectionhead">Output</h3><p>Print the value.
<h3 class="pview__sectionhead">Examples</h3>
<div class="pview__sample"><pre id="preSample1Input"> 7 &amp; λ\r\n\t8  </pre>
<pre id="preSample{output_id}Output">&lt;ok&gt;  </pre>
<div class="pview__samplenotes">Print any valid answer. Absolute error.</div></div></div>'''


def task_list(labels=('A', 'B', 'C'), foreign=False, next_page=False):
    links = ''.join(f'<tr><td><a class="plist__name" href="{("https://other.invalid/p/one" if foreign and i == 0 else "/p/" + slug)}">{label}.\n Task {i + 1}</a></td></tr>'
                    for i, (label, slug) in enumerate(zip(labels, ('one', 'two', 'three'))))
    return '<!doctype html><h1>Synthetic Contest</h1><table class="plist">' + links + '</table>' + ('<a href="?start=50">Next</a>' if next_page else '')


def problem_expect(limits=None, warnings=()):
    limits = {'time_ms': 3000, 'memory_bytes': 512 << 20} if limits is None else limits
    return dict(identity='toph:synthetic-edge', url=URL, title=TITLE, kind='batch',
                limits=limits, availability=dict(title=True, kind=True, time_ms='time_ms' in limits,
                                               memory_bytes='memory_bytes' in limits),
                warnings=list(warnings), samples=[dict(input=' 7 & λ\n\t8  \n', answer='<ok>  \n')])


def case(name, body='', *, expect=None, url=URL, selection='problem', wire=True, status=200, headers=()):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    expect = problem_expect() if expect is None else expect
    record = dict(adapter='toph', input=url, selection=selection, expect=expect)
    text = ''.join(f'{key} = {toml(value)}\n' for key, value in record.items())
    if wire:
        (directory / 'body-0.html').write_text(body, encoding='utf-8', newline='')
        exchange = dict(url=CONTEST if selection == 'contest' else URL, conditional=False,
                        status=status, headers=[['Content-Type', 'text/html; charset=utf-8']] + list(headers),
                        body='body-0.html', body_encoding='identity')
        text += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(text, encoding='utf-8', newline='\n')


def main():
    case('limit-spellings', page())
    case('malformed-limits', page(cpu='fast', memory='lots'),
         expect=problem_expect({}, ('limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}')))
    case('mismatched-sample-ids', page(output_id='2'), expect=dict(failure='parser_failure', reason='pairing'))
    case('missing-pview', '<h1>No problem view</h1>', expect=dict(failure='unrecognized', reason='markers'))
    case('html-variant', page(), url='http://www.toph.co/p/synthetic-edge.html/?statement=en')
    case('contest-three', task_list(), url='https://toph.co/c/synthetic-contest', selection='contest',
         expect=dict(identity='toph:synthetic-contest', url=CONTEST, title='Synthetic Contest',
                     availability=dict(title=True, kind=False, time_ms=False, memory_bytes=False), warnings=[],
                     members=[['A', 'toph:one'], ['B', 'toph:two'], ['C', 'toph:three']]))
    for name, body, reason in [('contest-next', task_list(next_page=True), 'too_many'),
                               ('contest-bad-label', task_list(labels=('a', 'B', 'C')), 'label'),
                               ('contest-foreign', task_list(foreign=True), 'member')]:
        case(name, body, url=CONTEST, selection='contest', expect=dict(failure='parser_failure', reason=reason))
    for index, path in enumerate(('/_', '/api', '/arena', '/authorize', '/contests/training',
                                  '/login/', '/s/', '/search', '/settings')):
        case(f'robots-{index + 1}', url='https://toph.co' + path, wire=False,
             expect=dict(failure='unsupported', reason='url'))
    case('login-redirect', status=302, headers=[['Location', '/login/?next=/p/synthetic-edge']],
         expect=dict(failure='auth_required', reason=''))


if __name__ == '__main__':
    main()
