from pathlib import Path
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread
import os,sys,time,subprocess as sp,json,urllib.parse as u,re,ast
p=Path.cwd()
home=p/'isolated'
home.mkdir(exist_ok=True,mode=0o700)
env=dict(PATH=os.environ['PATH'],HOME=str(home),LANG='C.UTF-8',AGENT_BROWSER_EXECUTABLE_PATH='/usr/bin/chromium',XDG_RUNTIME_DIR=str(home))
class Page(BaseHTTPRequestHandler):
 def log_message(self,*a): pass
 def do_GET(self):
  body=b'''<!doctype html><html><body><h1>Static canary</h1><a href="/page2">Sample link</a><p id="msg">pending</p><script>document.querySelector("#msg").textContent="Dynamic canary";</script></body></html>'''
  self.send_response(200);self.send_header('Content-Type','text/html');self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
srv=ThreadingHTTPServer(('127.0.0.1',0),Page)
Thread(target=srv.serve_forever,daemon=True).start()
def run(*a):
 r=sp.run(a,env=env,stdout=sp.PIPE,stderr=sp.PIPE,text=True,timeout=30)
 if r.returncode:raise ValueError((r.stderr or r.stdout)[-450:])
 return r.stdout
def test(engine,key,url):
 start=time.monotonic()
 remote=url.startswith('https:')
 origin='https://'+u.urlsplit(url).netloc
 cli=[str(p/'original/target/debug/h5i'),'browser']
 sid='jncheck'+str(os.getpid())+key
 try:
  if engine=='rust':
   out=run(str(p/'standalone/target/debug/h5i-browser'),'open','--text',*(['--no-loopback','--allow',origin] if remote else ['--script']),url)
  else:
   run(*cli,'open','--session',sid,'--expires-in','90',*(['--no-loopback'] if remote else []),url)
   out=run(*cli,'snapshot','--session',sid)
  (p/(engine+'-'+key+'.txt')).write_text(out)
  print(engine,key,round(time.monotonic()-start,2),len(out),out[:130].strip(),flush=True)
  return out
 except Exception as e:
  print(engine,key,'ERROR',str(e)[:450],flush=True)
  return ''
 finally:
  if engine=='chrome':
   try: run(*cli,'close','--session',sid,'--capture-drop')
   except Exception as e: print('close',str(e)[:140])
cases={'local':f'http://127.0.0.1:{srv.server_port}/','python':'https://docs.python.org/3/','wigan':'https://en.wikipedia.org/wiki/Wigan_Athletic_F.C.','ddg':'https://html.duckduckgo.com/html/?q=Python+official+documentation','google':'https://www.google.com/search?q=Python+official+documentation'}
for key in sys.argv[2:]:
 test(sys.argv[1],key,cases[key])
srv.shutdown()
