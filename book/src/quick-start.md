# Test your first solution

Test a sum solution against one sample, then fix a wrong answer. You need
`python3`. This example uses one synthetic saved page so you can follow it
without a network connection. Its CSES URL is an identity for this demo;
the page below is not a downloaded CSES statement.

Create an empty directory and initialise it:

```sh
mkdir practice
cd practice
cpf init
```

![A workspace is initialised](images/generated/init.svg)

cpf creates `cpforge.toml` and its workspace records. Put this in
`cpforge.toml`, replacing the initial contents:

```toml
schema = 1
default_language = "python"

[workspace]
active = "active"

[run]
deadline_s = "10s"
```

Save this tiny page as `saved.html`. Its sample asks for `1 + 2`:

```html
<h1>New Problem</h1><ul class="task-constraints"><li>Time limit: 2 s</li><li>Memory limit: 1024 MB</li></ul><div class="md"><h4>Example 1</h4><p><b>Input:</b></p><pre>1 2</pre><p><b>Output:</b></p><pre>3</pre></div>
```

Fetch its sample and select the problem:

```sh
cpf fetch https://cses.fi/problemset/task/1 --from-html saved.html
cpf switch cses:1
```

![cpf reads the saved page and creates the problem](images/generated/fetch.svg)

The problem lives in `problems/cses/1/`. Fetch records the URL, title, limits
and sample files. `switch` saves the selection and makes `active` point to
that problem directory. Create `problems/cses/1/main.py` with a deliberate bug:

```python
a, b = map(int, input().split())
print(a - b)
```

Run the sample from the workspace root:

```sh
cpf test
```

![The subtraction solution gets a wrong answer](images/generated/quick-wrong.svg)

`WA` means the output differs from the answer. Here you print `-1` instead
of `3`. The command exits with status 1. Change the source to:

```python
a, b = map(int, input().split())
print(a + b)
```

Run the same command again:

```sh
cpf test
```

![The fixed solution passes](images/generated/quick-fixed.svg)

`OK` means the registered sample passes. It does not prove your algorithm
works for every input. Add edge cases in [testing](testing.md), or learn
how to [fetch your own problem](fetching.md). Keep this workspace for the
next chapter. Later chapters say when they start a separate local example.
