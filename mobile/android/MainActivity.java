package dev.seven.prototype;
import android.app.*; import android.content.*; import android.os.*; import android.net.Uri; import android.database.Cursor; import android.provider.*; import android.widget.*; import java.io.*; import java.nio.file.*; import java.util.*;
public class MainActivity extends Activity {
 static final int OPEN=1, EXTRACT=2, COMPRESS=3, DEST=4;
 TextView status; LinearLayout panel; File job, result;
 @Override public void onCreate(Bundle s){super.onCreate(s); panel=new LinearLayout(this);panel.setOrientation(1);panel.setPadding(32,100,32,32);setContentView(panel);
 Button a=new Button(this);a.setText("Browse archive");a.setOnClickListener(v->pick(OPEN));panel.addView(a);
 Button b=new Button(this);b.setText("Extract archive");b.setOnClickListener(v->pick(EXTRACT));panel.addView(b);
 Button c=new Button(this);c.setText("Compress files to ZIP");c.setOnClickListener(v->pick(COMPRESS));panel.addView(c);
 status=new TextView(this);android.widget.ScrollView scroll=new ScrollView(this);scroll.addView(status);panel.addView(scroll);}
 void pick(int op){ Intent i=new Intent(Intent.ACTION_OPEN_DOCUMENT); i.setType("*/*");i.addCategory(Intent.CATEGORY_OPENABLE);i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE,true);startActivityForResult(i,op);}
 @Override protected void onActivityResult(int op,int code,Intent data){super.onActivityResult(op,code,data); if(code!=RESULT_OK||data==null)return;
 if(op==DEST){File j=job,r=result; job=null;result=null; Uri uri=data.getData();work(()->{try{export(DocumentsContract.buildDocumentUriUsingTree(uri,DocumentsContract.getTreeDocumentId(uri)),r);info("Saved in selected folder.");}finally{remove(j);}});return;}
 ArrayList<Uri> uris=new ArrayList<>(); if(data.getClipData()!=null){for(int n=0;n<data.getClipData().getItemCount();n++)uris.add(data.getClipData().getItemAt(n).getUri());} else if(data.getData()!=null)uris.add(data.getData());
 work(()->{if(uris.isEmpty())return; if(job!=null){remove(job);job=null;result=null;}
 File temp=Files.createTempDirectory(getCacheDir().toPath(),"seven-").toFile();boolean keep=false;
 try{File source=new File(temp,"input");if(!source.mkdir())throw new IOException("Unable to prepare input");
 ArrayList<String> paths=new ArrayList<>(); for(Uri u:uris){String name;try(Cursor c=getContentResolver().query(u,new String[]{OpenableColumns.DISPLAY_NAME},null,null,null)){if(c==null||!c.moveToFirst())throw new IOException("Cannot read selected filename");name=c.getString(0);}
 if(name==null||name.isEmpty()||name.equals(".")||name.equals("..")||name.contains("/")||name.contains("\\"))throw new IOException("Invalid filename");
 File f=new File(source,name);try(InputStream in=getContentResolver().openInputStream(u); OutputStream out=Files.newOutputStream(f.toPath(),StandardOpenOption.CREATE_NEW,StandardOpenOption.WRITE)){copy(in,out);}paths.add(f.getAbsolutePath());}
 String first=paths.get(0); if(op!=COMPRESS&&paths.size()>1){String basename=first.replaceFirst("\\.[0-9]{3,}$","");for(String p:paths)if(!p.matches(java.util.regex.Pattern.quote(basename)+"\\.[0-9]{3,}$"))throw new IOException("Select one archive or parts from the same set.");}
 if(op==OPEN)info(run("list",first));else{File out=new File(temp,op==COMPRESS?"Archive.zip":"Extracted"); if(op==COMPRESS){paths.add(0,out.getAbsolutePath());paths.add(0,"create");run(paths.toArray(new String[0]));}else run("extract",first,out.getAbsolutePath());
 job=temp;result=out;keep=true;runOnUiThread(()->startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE),DEST));}
 }finally{if(!keep)remove(temp);}});}
 interface Job{void run()throws Exception;}
 void work(Job j){for(int i=0;i<3;i++)panel.getChildAt(i).setEnabled(false);info("Working…");new Thread(()->{try{j.run();}catch(Exception e){info(e.getMessage());}finally{runOnUiThread(()->{for(int i=0;i<3;i++)panel.getChildAt(i).setEnabled(true);});}}).start();}
 void info(String s){runOnUiThread(()->status.setText(s));}
 static void copy(InputStream in,OutputStream out)throws IOException{if(in==null||out==null)throw new IOException("Cannot open the selected file");byte[] b=new byte[65536];for(int n;(n=in.read(b))!=-1;)out.write(b,0,n);}
 String run(String... args)throws Exception{ArrayList<String> cmd=new ArrayList<>();cmd.add(getApplicationInfo().nativeLibraryDir+"/libseven_cli.so");Collections.addAll(cmd,args);
 java.lang.Process p=new ProcessBuilder(cmd).redirectErrorStream(true).start(); StringBuilder output=new StringBuilder(); try(BufferedReader r=new BufferedReader(new InputStreamReader(p.getInputStream()))){char[] b=new char[8192];for(int n;(n=r.read(b))!=-1;)if(output.length()<128000)output.append(b,0,n);}
 if(p.waitFor()!=0)throw new IOException(output.toString());return output.toString();}
 void export(Uri dir,File file)throws IOException{boolean d=file.isDirectory();Uri dest=DocumentsContract.createDocument(getContentResolver(),dir,d?DocumentsContract.Document.MIME_TYPE_DIR:"application/zip",file.getName());
 if(dest==null)throw new IOException("The chosen provider could not create "+file.getName());if(d){File[] children=file.listFiles();if(children==null)throw new IOException("Unable to list output");for(File f:children)export(dest,f);}else try(InputStream in=new FileInputStream(file);OutputStream out=getContentResolver().openOutputStream(dest)){copy(in,out);}}
 static void remove(File file){if(file==null)return;File[] children=file.listFiles();if(children!=null)for(File f:children)remove(f);file.delete();}
}
