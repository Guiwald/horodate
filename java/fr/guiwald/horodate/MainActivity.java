package fr.guiwald.horodate;

import android.app.NativeActivity;
import android.content.Intent;
import android.content.UriPermission;
import android.net.Uri;

import java.io.OutputStream;

/**
 * L'activité de Horodate : une NativeActivity (l'interface est dessinée en Rust par Slint),
 * plus ce que le code natif ne peut pas faire seul, comme recevoir le résultat du sélecteur de fichiers.
 */
public class MainActivity extends NativeActivity {

    /** Enregistrée par le code Rust au démarrage (src/android.rs). uri vaut null si rien n'a été choisi. */
    static native void nativeOnDocument(int request, String uri);

    /** Ouvre « Créer un document » (Drive, stockage du téléphone…). Appelable depuis n'importe quel fil. */
    public void createDocument(final int request, final String name, final String mime) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType(mime);
                intent.putExtra(Intent.EXTRA_TITLE, name);
                try {
                    startActivityForResult(intent, request);
                } catch (Exception e) {
                    nativeOnDocument(request, null);
                }
            }
        });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        String uri = null;
        if (result == RESULT_OK && data != null && data.getData() != null) {
            Uri u = data.getData();
            int flags = data.getFlags()
                    & (Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            try {
                getContentResolver().takePersistableUriPermission(u, flags);
            } catch (Exception e) {
                // Le fournisseur ne permet pas de garder la permission : isPersisted le dira.
            }
            uri = u.toString();
        }
        nativeOnDocument(request, uri);
    }

    /** Remplace le contenu du document. Rend "ok:<mode>" ou le message d'erreur. */
    public String writeUri(String uri, byte[] data) {
        Uri u = Uri.parse(uri);
        String[] modes = {"wt", "rwt", "w"};
        String erreur = "aucun mode d'écriture accepté";
        for (String mode : modes) {
            OutputStream os = null;
            try {
                os = getContentResolver().openOutputStream(u, mode);
                if (os == null) {
                    erreur = "openOutputStream(" + mode + ") a rendu null";
                    continue;
                }
                os.write(data);
                os.flush();
                os.close();
                os = null;
                return "ok:" + mode;
            } catch (Exception e) {
                erreur = mode + " : " + e;
            } finally {
                if (os != null) {
                    try { os.close(); } catch (Exception ignored) { }
                }
            }
        }
        return erreur;
    }

    /** Vrai si la permission d'écrire dans uri est gardée par le système (survit au redémarrage). */
    public boolean isPersisted(String uri) {
        for (UriPermission p : getContentResolver().getPersistedUriPermissions()) {
            if (p.getUri().toString().equals(uri) && p.isWritePermission()) {
                return true;
            }
        }
        return false;
    }
}
