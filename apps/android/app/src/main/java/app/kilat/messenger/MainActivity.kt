package app.kilat.messenger

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.kilat_core.*
import java.text.SimpleDateFormat
import java.util.*

/**
 * Kilat Android — Native Kotlin + Jetpack Compose companion powered by `kilat-core` (Rust + UniFFI).
 * Full feature parity: guided pairing, FTS5 search, media preview/send, replies/reactions/edits/revokes,
 * Cyber Shield, Dossier, Safe Vault, Streak, Promises, Scheduled Messages, Link X-Ray & Kilat Together.
 */
class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val dataDir = filesDir.resolve("kilat-default").apply { mkdirs() }.absolutePath
        setContent {
            MaterialTheme(
                colorScheme = darkColorScheme(
                    primary = Color(0xFF10B981),
                    onPrimary = Color(0xFF052E16),
                    secondary = Color(0xFF3B82F6),
                    background = Color(0xFF0F1217),
                    surface = Color(0xFF161B22),
                    surfaceVariant = Color(0xFF212834)
                )
            ) {
                KilatAndroidApp(dataDir = dataDir)
            }
        }
    }
}

private val KilatAccent = Color(0xFF10B981)
private val KilatAccentDark = Color(0xFF065F46)
private val KilatPink = Color(0xFFEC4899)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun KilatAndroidApp(dataDir: String) {
    val scope = rememberCoroutineScope()
    var client by remember { mutableStateOf<KilatClient?>(null) }
    var snapshot by remember { mutableStateOf<WaSessionSnapshot?>(null) }
    var chats by remember { mutableStateOf<List<WaChat>>(emptyList()) }
    var selectedChat by remember { mutableStateOf<WaChat?>(null) }
    var messages by remember { mutableStateOf<List<WaMessage>>(emptyList()) }
    var searchQuery by remember { mutableStateOf("") }
    var searchHits by remember { mutableStateOf<List<WaSearchHit>>(emptyList()) }
    var phoneInput by remember { mutableStateOf("") }
    var initError by remember { mutableStateOf<String?>(null) }
    var pairError by remember { mutableStateOf<String?>(null) }
    var initAttempt by remember { mutableIntStateOf(0) }
    var isRequestingCode by remember { mutableStateOf(false) }
    var isRefreshingQr by remember { mutableStateOf(false) }
    var activeScreen by remember { mutableStateOf("home") } // "home" | "vault" | "tools" | "dossier"
    var showTogether by remember { mutableStateOf(false) }
    var activeTrust by remember { mutableStateOf<CallerTrustReport?>(null) }
    var activeStreak by remember { mutableStateOf<WaStreakInfo?>(null) }
    var statusNotice by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(statusNotice) {
        if (statusNotice != null) {
            delay(2500L)
            statusNotice = null
        }
    }

    LaunchedEffect(snapshot?.phase, snapshot?.pairCode, snapshot?.qrCode, snapshot?.errorMessage) {
        val snap = snapshot ?: return@LaunchedEffect
        if (isRequestingCode && (
                !snap.pairCode.isNullOrBlank() ||
                    !snap.errorMessage.isNullOrBlank() ||
                    snap.phase == "error" ||
                    snap.phase == "connected" ||
                    snap.phase == "syncing"
                )
        ) {
            isRequestingCode = false
        }
        if (isRefreshingQr && (
                !snap.qrCode.isNullOrBlank() ||
                    !snap.errorMessage.isNullOrBlank() ||
                    snap.phase == "error" ||
                    snap.phase == "connected" ||
                    snap.phase == "syncing"
                )
        ) {
            isRefreshingQr = false
        }
    }

    LaunchedEffect(initAttempt) {
        initError = null
        val loadedClient: KilatClient
        try {
            loadedClient = withContext(Dispatchers.IO) {
                KilatClient.openWithKeychain("default", dataDir)
            }
            client = loadedClient
        } catch (t: Throwable) {
            val detail = buildString {
                append(t::class.simpleName ?: "Error")
                val msg = t.message?.takeIf { it.isNotBlank() }
                if (msg != null) append(": ").append(msg)
                val causeMsg = t.cause?.message?.takeIf { it.isNotBlank() }
                if (causeMsg != null && causeMsg != msg) append(" (").append(causeMsg).append(")")
            }
            initError = detail
            return@LaunchedEffect
        }

        try {
            val initial = withContext(Dispatchers.IO) { loadedClient.startWhatsapp(false) }
            val initialChats = withContext(Dispatchers.IO) {
                runCatching { loadedClient.listWhatsappChats() }.getOrDefault(emptyList())
            }
            snapshot = initial
            chats = initialChats

            var rev = initial.revision
            while (isActive) {
                val next = withContext(Dispatchers.IO) {
                    loadedClient.waitForWhatsappUpdate(rev, 25_000UL)
                }
                rev = next.revision
                snapshot = next
                if (next.phase == "connected" || next.phase == "syncing") {
                    val refreshedChats = withContext(Dispatchers.IO) {
                        runCatching { loadedClient.listWhatsappChats() }.getOrNull()
                    }
                    if (refreshedChats != null) chats = refreshedChats
                    val cur = selectedChat
                    if (cur != null) {
                        val refreshedMsgs = withContext(Dispatchers.IO) {
                            runCatching {
                                loadedClient.listWhatsappMessages(cur.jid, 60U, null)
                            }.getOrNull()
                        }
                        if (refreshedMsgs != null) messages = refreshedMsgs
                    }
                }
            }
        } catch (t: Throwable) {
            pairError = "${t::class.simpleName ?: "Error"}: ${t.message ?: "Koneksi WhatsApp gagal"}"
        }
    }

    LaunchedEffect(searchQuery) {
        val c = client ?: return@LaunchedEffect
        val q = searchQuery.trim()
        if (q.length < 2) {
            searchHits = emptyList()
            return@LaunchedEffect
        }
        searchHits = withContext(Dispatchers.IO) {
            runCatching { c.searchWhatsappMessages(q, 25U) }.getOrDefault(emptyList())
        }
    }

    LaunchedEffect(selectedChat?.jid) {
        val c = client ?: return@LaunchedEffect
        val chat = selectedChat ?: return@LaunchedEffect
        val tz = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 1000L
        val loadedMsgs = withContext(Dispatchers.IO) {
            runCatching { c.listWhatsappMessages(chat.jid, 60U, null) }.getOrDefault(emptyList())
        }
        val trust = withContext(Dispatchers.IO) {
            runCatching { c.evaluateCallerTrust(chat.jid) }.getOrNull()
        }
        val streak = withContext(Dispatchers.IO) {
            runCatching { c.getWhatsappStreak(chat.jid, tz) }.getOrNull()
        }
        withContext(Dispatchers.IO) { runCatching { c.markWhatsappChatRead(chat.jid) } }
        val refreshedChats = withContext(Dispatchers.IO) {
            runCatching { c.listWhatsappChats() }.getOrDefault(chats)
        }
        messages = loadedMsgs
        activeTrust = trust
        activeStreak = streak
        chats = refreshedChats
    }

    val phase = snapshot?.phase ?: if (initError != null) "error" else "connecting"
    val isReady = phase == "connected" || (phase == "syncing" && chats.isNotEmpty())
    val visibleError = initError ?: pairError ?: snapshot?.errorMessage?.takeIf { it.isNotBlank() }

    if (!isReady) {
        PairingScreen(
            snapshot = snapshot,
            engineReady = client != null,
            hasInitError = initError != null,
            phoneInput = phoneInput,
            errorText = visibleError,
            isRequestingCode = isRequestingCode,
            isRefreshingQr = isRefreshingQr,
            onDismissError = { if (initError == null) pairError = null },
            onRetryInit = {
                initError = null
                pairError = null
                initAttempt++
            },
            onPhoneChange = {
                phoneInput = it
                if (pairError != null) pairError = null
            },
            onRequestPairCode = {
                val c = client ?: return@PairingScreen
                val normalized = normalizePhonePreview(phoneInput)
                if (normalized.length < 8) {
                    pairError = "Masukkan nomor WhatsApp lengkap (contoh: 081234567890 atau 6281234567890)."
                    return@PairingScreen
                }
                pairError = null
                isRequestingCode = true
                scope.launch {
                    val result = withContext(Dispatchers.IO) {
                        runCatching { c.startWhatsappPairCode(normalized) }
                    }
                    result.onSuccess { snap ->
                        snapshot = snap
                    }.onFailure { err ->
                        pairError = "${err::class.simpleName ?: "Error"}: ${err.message ?: "Gagal meminta kode tautan."}"
                        isRequestingCode = false
                    }
                }
            },
            onRefreshQr = {
                val c = client ?: return@PairingScreen
                pairError = null
                isRefreshingQr = true
                scope.launch {
                    val result = withContext(Dispatchers.IO) {
                        runCatching { c.startWhatsapp(true) }
                    }
                    result.onSuccess { snap ->
                        snapshot = snap
                    }.onFailure { err ->
                        pairError = "${err::class.simpleName ?: "Error"}: ${err.message ?: "Gagal memuat ulang kode QR."}"
                        isRefreshingQr = false
                    }
                }
            }
        )
        return
    }

    val activeClient = client ?: return

    if (activeScreen == "vault") {
        SafeVaultScreen(client = activeClient, onBack = { activeScreen = "home" })
        return
    }

    if (activeScreen == "tools") {
        ToolsHubScreen(
            client = activeClient,
            chats = chats,
            onBack = { activeScreen = "home" },
            onOpenChat = { opened ->
                selectedChat = opened
                activeScreen = "home"
            },
            onLoggedOut = {
                selectedChat = null
                chats = emptyList()
                activeScreen = "home"
                initAttempt++
            }
        )
        return
    }

    val currentChat = selectedChat
    if (activeScreen == "dossier" && currentChat != null) {
        ContactDossierScreen(
            client = activeClient,
            chat = currentChat,
            onBack = { activeScreen = "home" }
        )
        return
    }

    if (currentChat != null) {
        ChatDetailScreen(
            chat = currentChat,
            messages = messages,
            trust = activeTrust,
            streak = activeStreak,
            statusNotice = statusNotice,
            onBack = { selectedChat = null },
            onOpenTogether = { showTogether = true },
            onOpenDossier = { activeScreen = "dossier" },
            onLoadMedia = { msgId ->
                withContext(Dispatchers.IO) {
                    runCatching { activeClient.downloadWhatsappMedia(currentChat.jid, msgId) }.getOrNull()
                }
            },
            onAnalyzeRisk = { msg ->
                withContext(Dispatchers.IO) {
                    runCatching { activeClient.analyzeMessageRisk(msg.bodyText, msg.mediaFileName) }.getOrNull()
                }
            },
            onSendText = { text, replyTo ->
                scope.launch {
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            if (replyTo != null) {
                                activeClient.sendWhatsappReply(
                                    currentChat.jid,
                                    text,
                                    replyTo.id,
                                    replyTo.senderJid,
                                    replyTo.bodyText.take(120)
                                )
                            } else {
                                activeClient.sendWhatsappText(currentChat.jid, text)
                            }
                            Pair(
                                activeClient.listWhatsappMessages(currentChat.jid, 60U, null),
                                activeClient.listWhatsappChats()
                            )
                        }
                    }
                    res.onSuccess { (m, ch) ->
                        messages = m
                        chats = ch
                    }.onFailure { statusNotice = it.message ?: "Gagal mengirim pesan" }
                }
            },
            onSendMedia = { fileName, mime, bytes, caption ->
                scope.launch {
                    statusNotice = "Mengirim media..."
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            activeClient.sendWhatsappMedia(currentChat.jid, fileName, mime, bytes, caption)
                            Pair(
                                activeClient.listWhatsappMessages(currentChat.jid, 60U, null),
                                activeClient.listWhatsappChats()
                            )
                        }
                    }
                    res.onSuccess { (m, ch) ->
                        messages = m
                        chats = ch
                        statusNotice = "Media terkirim"
                    }.onFailure { statusNotice = it.message ?: "Gagal mengirim media" }
                }
            },
            onEditMessage = { msg, newText ->
                scope.launch {
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            activeClient.editWhatsappMessage(currentChat.jid, msg.id, newText)
                            activeClient.listWhatsappMessages(currentChat.jid, 60U, null)
                        }
                    }
                    res.onSuccess { messages = it; statusNotice = "Pesan diperbarui" }
                        .onFailure { statusNotice = it.message ?: "Gagal mengedit pesan" }
                }
            },
            onDeleteMessage = { msg ->
                scope.launch {
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            activeClient.revokeWhatsappMessage(currentChat.jid, msg.id, true)
                            activeClient.listWhatsappMessages(currentChat.jid, 60U, null)
                        }
                    }
                    res.onSuccess { messages = it; statusNotice = "Pesan ditarik" }
                        .onFailure { statusNotice = it.message ?: "Gagal menghapus pesan" }
                }
            },
            onReact = { msg, emoji ->
                scope.launch {
                    withContext(Dispatchers.IO) {
                        runCatching {
                            activeClient.sendWhatsappReaction(
                                currentChat.jid,
                                msg.id,
                                msg.senderJid,
                                msg.isFromMe,
                                emoji
                            )
                        }
                        messages = runCatching { activeClient.listWhatsappMessages(currentChat.jid, 60U, null) }.getOrDefault(messages)
                    }
                }
            },
            onSaveEvidence = { msg ->
                scope.launch {
                    withContext(Dispatchers.IO) {
                        runCatching {
                            activeClient.saveEvidenceItem(currentChat.jid, msg.id, "evidence", "Disimpan dari Android")
                        }
                    }
                    statusNotice = "Tersimpan di Evidence Vault"
                }
            },
            onAddPromise = { msg ->
                scope.launch {
                    withContext(Dispatchers.IO) {
                        runCatching {
                            activeClient.addWhatsappPromise(currentChat.jid, msg.id, msg.bodyText.take(120), "")
                        }
                    }
                    statusNotice = "Ditambahkan ke Radar Janji"
                }
            }
        )
        if (showTogether) {
            KilatTogetherDialog(
                onDismiss = { showTogether = false },
                onSendToken = { token ->
                    showTogether = false
                    scope.launch {
                        val updated = withContext(Dispatchers.IO) {
                            runCatching {
                                activeClient.sendWhatsappText(currentChat.jid, token)
                                activeClient.listWhatsappMessages(currentChat.jid, 60U, null)
                            }.getOrNull()
                        }
                        if (updated != null) messages = updated
                    }
                }
            )
        }
    } else {
        ChatListScreen(
            chats = chats,
            searchHits = searchHits,
            searchQuery = searchQuery,
            phase = phase,
            errorText = visibleError,
            onSearchChange = { searchQuery = it },
            onSelectChat = { selectedChat = it },
            onOpenVault = { activeScreen = "vault" },
            onOpenTools = { activeScreen = "tools" },
            onOpenDossier = { chat ->
                selectedChat = chat
                activeScreen = "dossier"
            },
            onChatAction = { chat, action ->
                scope.launch {
                    withContext(Dispatchers.IO) {
                        runCatching {
                            when (action) {
                                "pin" -> activeClient.setWhatsappChatPinned(chat.jid, !chat.pinned)
                                "mute" -> activeClient.setWhatsappChatMuted(chat.jid, !chat.muted)
                                "archive" -> activeClient.setWhatsappChatArchived(chat.jid, !chat.archived)
                                "unread" -> activeClient.setWhatsappChatUnread(chat.jid, true)
                                "lock" -> activeClient.setWhatsappChatLocked(chat.jid, !chat.locked)
                            }
                        }
                        chats = runCatching { activeClient.listWhatsappChats() }.getOrDefault(chats)
                    }
                }
            },
            onRefresh = {
                scope.launch {
                    val refreshed = withContext(Dispatchers.IO) {
                        val ch = runCatching { activeClient.listWhatsappChats() }.getOrDefault(chats)
                        val sn = runCatching { activeClient.startWhatsapp(false) }.getOrNull()
                        Pair(ch, sn)
                    }
                    chats = refreshed.first
                    if (refreshed.second != null) snapshot = refreshed.second
                }
            }
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PairingScreen(
    snapshot: WaSessionSnapshot?,
    engineReady: Boolean,
    hasInitError: Boolean,
    phoneInput: String,
    errorText: String?,
    isRequestingCode: Boolean,
    isRefreshingQr: Boolean,
    onDismissError: () -> Unit,
    onRetryInit: () -> Unit,
    onPhoneChange: (String) -> Unit,
    onRequestPairCode: () -> Unit,
    onRefreshQr: () -> Unit
) {
    var selectedTab by remember { mutableIntStateOf(0) }
    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }
    var copiedNotice by remember { mutableStateOf(false) }
    var errorCopied by remember { mutableStateOf(false) }
    val clipboard = LocalClipboardManager.current
    val context = LocalContext.current
    val scrollState = rememberScrollState()

    val phase = snapshot?.phase ?: if (hasInitError) "error" else "connecting"
    val normalizedPhone = remember(phoneInput) { normalizePhonePreview(phoneInput) }

    LaunchedEffect(Unit) {
        while (isActive) {
            nowMs = System.currentTimeMillis()
            delay(1000L)
        }
    }
    LaunchedEffect(copiedNotice) { if (copiedNotice) { delay(2500L); copiedNotice = false } }
    LaunchedEffect(errorCopied) { if (errorCopied) { delay(2000L); errorCopied = false } }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Box(
                            modifier = Modifier.size(30.dp).clip(RoundedCornerShape(9.dp)).background(KilatAccentDark),
                            contentAlignment = Alignment.Center
                        ) {
                            Icon(Icons.Default.Bolt, contentDescription = null, tint = Color.White, modifier = Modifier.size(18.dp))
                        }
                        Spacer(Modifier.width(10.dp))
                        Text("Tautkan Kilat", fontWeight = FontWeight.SemiBold)
                    }
                }
            )
        }
    ) { pad ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(pad)
                .imePadding()
                .verticalScroll(scrollState)
                .padding(horizontal = 18.dp, vertical = 14.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            Text(
                "Hubungkan WhatsApp Anda ke Kilat secara terenkripsi E2EE. Pilih cara yang paling mudah:",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center
            )

            Surface(tonalElevation = 1.dp, shape = RoundedCornerShape(999.dp)) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    if (!engineReady && !hasInitError) {
                        CircularProgressIndicator(modifier = Modifier.size(12.dp), strokeWidth = 2.dp, color = KilatAccent)
                        Text("Menyiapkan mesin enkripsi...", style = MaterialTheme.typography.labelSmall)
                    } else if (hasInitError) {
                        Icon(Icons.Default.ErrorOutline, contentDescription = null, modifier = Modifier.size(14.dp), tint = MaterialTheme.colorScheme.error)
                        Text("Mesin enkripsi gagal dimulai", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.error)
                    } else {
                        Box(modifier = Modifier.size(8.dp).clip(CircleShape).background(KilatAccent))
                        Text("Mesin siap · ${friendlyPhaseLabel(phase)}", style = MaterialTheme.typography.labelSmall)
                    }
                }
            }

            if (phase == "syncing") {
                Surface(tonalElevation = 3.dp, shape = RoundedCornerShape(14.dp), modifier = Modifier.fillMaxWidth()) {
                    Column(
                        modifier = Modifier.padding(18.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Icon(Icons.Default.CheckCircle, contentDescription = null, tint = KilatAccent, modifier = Modifier.size(34.dp))
                        Text("Berhasil tertaut! Menyinkronkan chat...", fontWeight = FontWeight.SemiBold)
                        LinearProgressIndicator(
                            progress = { (snapshot?.syncProgress?.coerceIn(5, 100) ?: 5) / 100f },
                            modifier = Modifier.fillMaxWidth(),
                            color = KilatAccent
                        )
                        Text("${snapshot?.syncedChats ?: 0} percakapan telah dimuat", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }

            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                SegmentedButton(
                    selected = selectedTab == 0,
                    onClick = { selectedTab = 0 },
                    shape = SegmentedButtonDefaults.itemShape(index = 0, count = 2),
                    icon = { Icon(Icons.Default.Pin, contentDescription = null, modifier = Modifier.size(16.dp)) }
                ) { Text("Kode 8 Digit") }
                SegmentedButton(
                    selected = selectedTab == 1,
                    onClick = { selectedTab = 1 },
                    shape = SegmentedButtonDefaults.itemShape(index = 1, count = 2),
                    icon = { Icon(Icons.Default.QrCode2, contentDescription = null, modifier = Modifier.size(16.dp)) }
                ) { Text("Scan QR") }
            }

            if (!errorText.isNullOrBlank()) {
                Surface(color = MaterialTheme.colorScheme.errorContainer, shape = RoundedCornerShape(12.dp), modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            Icon(Icons.Default.ErrorOutline, contentDescription = null, tint = MaterialTheme.colorScheme.error, modifier = Modifier.size(20.dp))
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    if (hasInitError) "Gagal memulai Kilat di HP" else "Tautan belum berhasil",
                                    fontWeight = FontWeight.SemiBold,
                                    color = MaterialTheme.colorScheme.onErrorContainer,
                                    style = MaterialTheme.typography.labelLarge
                                )
                                Text(errorText, color = MaterialTheme.colorScheme.onErrorContainer, style = MaterialTheme.typography.bodySmall)
                            }
                            if (!hasInitError) {
                                IconButton(onClick = onDismissError, modifier = Modifier.size(24.dp)) {
                                    Icon(Icons.Default.Close, contentDescription = "Tutup error", tint = MaterialTheme.colorScheme.onErrorContainer, modifier = Modifier.size(16.dp))
                                }
                            }
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            if (hasInitError) {
                                Button(onClick = onRetryInit, modifier = Modifier.height(34.dp)) { Text("Coba Ulang", fontSize = 12.sp) }
                            }
                            OutlinedButton(
                                onClick = { clipboard.setText(AnnotatedString(errorText)); errorCopied = true },
                                modifier = Modifier.height(34.dp)
                            ) { Text(if (errorCopied) "Error Tersalin" else "Salin Error", fontSize = 12.sp) }
                        }
                    }
                }
            }

            if (selectedTab == 0) {
                Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(16.dp), modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        Text("Cara login di HP yang sama:", fontWeight = FontWeight.SemiBold)
                        StepLine("1", "Masukkan nomor WhatsApp Anda lalu tekan Minta Kode.")
                        StepLine("2", "Salin kode 8 digit yang muncul di bawah.")
                        StepLine("3", "Buka WhatsApp → titik tiga (⋮) → Perangkat Tertaut → Tautkan dengan nomor telepon.")
                        Surface(
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
                            shape = RoundedCornerShape(10.dp),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Text(
                                "Tips: Jika lama menghubungkan di HP yang sama, buka Kilat & WhatsApp berdampingan (Split Screen) atau atur Baterai Kilat → Tidak dibatasi.",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(10.dp)
                            )
                        }
                        HorizontalDivider()
                        OutlinedTextField(
                            value = phoneInput,
                            onValueChange = onPhoneChange,
                            label = { Text("Nomor WhatsApp") },
                            placeholder = { Text("Contoh: 081234567890") },
                            supportingText = {
                                if (phoneInput.isNotBlank() && normalizedPhone.length >= 8) Text("Akan dikirim sebagai: +$normalizedPhone")
                                else Text("Format Indonesia (08...) otomatis diubah ke +628...")
                            },
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Phone),
                            leadingIcon = { Icon(Icons.Default.Phone, contentDescription = null) },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth()
                        )
                        Button(
                            onClick = onRequestPairCode,
                            enabled = engineReady && !isRequestingCode && normalizedPhone.length >= 8,
                            modifier = Modifier.fillMaxWidth().height(48.dp)
                        ) {
                            if (!engineReady && !hasInitError) {
                                CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                Spacer(Modifier.width(10.dp))
                                Text("Menyiapkan Kilat...")
                            } else if (isRequestingCode) {
                                CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                                Spacer(Modifier.width(10.dp))
                                Text("Menghubungi WhatsApp...")
                            } else {
                                Text("Minta Kode Tautan 8 Digit", fontWeight = FontWeight.SemiBold)
                            }
                        }

                        val pairCode = snapshot?.pairCode?.takeIf { it.isNotBlank() }
                        if (pairCode != null) {
                            val remainSecs = ((snapshot.pairCodeExpiresAtMs - nowMs) / 1000L).coerceAtLeast(0L)
                            Surface(color = KilatAccentDark.copy(alpha = 0.28f), shape = RoundedCornerShape(14.dp), modifier = Modifier.fillMaxWidth()) {
                                Column(
                                    modifier = Modifier.padding(16.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(10.dp)
                                ) {
                                    Text("Masukkan kode ini di WhatsApp:", style = MaterialTheme.typography.labelMedium)
                                    Text(pairCode, fontSize = 30.sp, fontWeight = FontWeight.Bold, fontFamily = FontFamily.Monospace, letterSpacing = 2.sp)
                                    if (snapshot.pairCodeExpiresAtMs > 0L) {
                                        Text(
                                            if (remainSecs > 0L) "Berlaku $remainSecs detik lagi" else "Kode kedaluwarsa — minta kode baru",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = if (remainSecs > 15L) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.error
                                        )
                                    }
                                    Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        OutlinedButton(
                                            onClick = { clipboard.setText(AnnotatedString(pairCode.replace("-", ""))); copiedNotice = true },
                                            modifier = Modifier.weight(1f)
                                        ) {
                                            Icon(if (copiedNotice) Icons.Default.Check else Icons.Default.ContentCopy, contentDescription = null, modifier = Modifier.size(16.dp))
                                            Spacer(Modifier.width(6.dp))
                                            Text(if (copiedNotice) "Tersalin!" else "Salin")
                                        }
                                        Button(onClick = { launchWhatsApp(context) }, modifier = Modifier.weight(1f)) {
                                            Icon(Icons.AutoMirrored.Filled.OpenInNew, contentDescription = null, modifier = Modifier.size(16.dp))
                                            Spacer(Modifier.width(6.dp))
                                            Text("Buka WA")
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(16.dp), modifier = Modifier.fillMaxWidth()) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp)
                    ) {
                        Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text("Cara scan QR dari HP lain:", fontWeight = FontWeight.SemiBold)
                            StepLine("1", "Buka WhatsApp di HP utama Anda.")
                            StepLine("2", "Pilih Pengaturan / menu ⋮ → Perangkat Tertaut.")
                            StepLine("3", "Ketuk Tautkan Perangkat lalu arahkan kamera ke QR ini.")
                        }
                        val qr = snapshot?.qrCode?.takeIf { it.isNotBlank() }
                        val qrRemain = if ((snapshot?.qrExpiresAtMs ?: 0L) > 0L) {
                            (((snapshot?.qrExpiresAtMs ?: 0L) - nowMs) / 1000L).coerceAtLeast(0L)
                        } else -1L
                        Box(
                            modifier = Modifier.size(236.dp).clip(RoundedCornerShape(16.dp)).background(Color.White).padding(10.dp),
                            contentAlignment = Alignment.Center
                        ) {
                            if (qr != null && phase != "qr_expired" && !isRefreshingQr) {
                                val bmp = remember(qr) { renderQrBitmap(qr, 512) }
                                if (bmp != null) {
                                    Image(bitmap = bmp.asImageBitmap(), contentDescription = "QR Pairing WhatsApp", modifier = Modifier.fillMaxSize())
                                }
                            } else if (phase == "qr_expired" || phase == "error" || phase == "logged_out" || hasInitError) {
                                Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                    Icon(Icons.Default.Refresh, contentDescription = null, tint = KilatAccentDark, modifier = Modifier.size(34.dp))
                                    Text(if (phase == "qr_expired") "QR kedaluwarsa" else "QR belum siap", color = Color.Black, fontWeight = FontWeight.SemiBold)
                                }
                            } else {
                                Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                    CircularProgressIndicator(color = KilatAccentDark)
                                    Text("Menyiapkan QR...", color = Color.DarkGray, style = MaterialTheme.typography.bodySmall)
                                }
                            }
                        }
                        if (qr != null && qrRemain >= 0L) {
                            Text(
                                if (qrRemain > 0L) "Kode QR aktif (${qrRemain}s)" else "Kode QR kedaluwarsa",
                                style = MaterialTheme.typography.labelSmall,
                                color = if (qrRemain > 10L) KilatAccent else MaterialTheme.colorScheme.error
                            )
                        } else {
                            Text("Status: ${friendlyPhaseLabel(phase)}", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        OutlinedButton(
                            onClick = if (hasInitError) onRetryInit else onRefreshQr,
                            enabled = !isRefreshingQr && (engineReady || hasInitError),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Icon(Icons.Default.Refresh, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(when { hasInitError -> "Coba Ulang Mesin"; isRefreshingQr -> "Memuat ulang..."; else -> "Muat Ulang Kode QR" })
                        }
                    }
                }
            }

            Spacer(Modifier.height(6.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Default.Lock, contentDescription = null, modifier = Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Text("Signal E2EE · SQLCipher AES-256 · Tanpa Server Pihak Ketiga", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
private fun StepLine(number: String, text: String) {
    Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Box(modifier = Modifier.size(20.dp).clip(CircleShape).background(KilatAccentDark), contentAlignment = Alignment.Center) {
            Text(number, fontSize = 11.sp, fontWeight = FontWeight.Bold, color = Color.White)
        }
        Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurface)
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
private fun ChatListScreen(
    chats: List<WaChat>,
    searchHits: List<WaSearchHit>,
    searchQuery: String,
    phase: String,
    errorText: String?,
    onSearchChange: (String) -> Unit,
    onSelectChat: (WaChat) -> Unit,
    onOpenVault: () -> Unit,
    onOpenTools: () -> Unit,
    onOpenDossier: (WaChat) -> Unit,
    onChatAction: (WaChat, String) -> Unit,
    onRefresh: () -> Unit
) {
    var filterMode by remember { mutableStateOf("all") } // "all" | "unread" | "groups" | "archived"
    var actionChat by remember { mutableStateOf<WaChat?>(null) }

    val filtered = remember(chats, searchQuery, filterMode) {
        val q = searchQuery.trim().lowercase()
        chats.filter { c ->
            val matchFilter = when (filterMode) {
                "unread" -> !c.archived && c.unreadCount > 0L
                "groups" -> !c.archived && c.isGroup
                "archived" -> c.archived
                else -> !c.archived
            }
            val matchSearch = q.isEmpty() || c.title.lowercase().contains(q) || (c.lastPreview?.lowercase()?.contains(q) == true)
            matchFilter && matchSearch
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text("Kilat", fontWeight = FontWeight.Bold)
                        Text(
                            friendlyPhaseLabel(phase),
                            style = MaterialTheme.typography.labelSmall,
                            color = if (phase == "connected") KilatAccent else MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                },
                actions = {
                    IconButton(onClick = onRefresh) { Icon(Icons.Default.Refresh, contentDescription = "Segarkan chat") }
                    IconButton(onClick = onOpenVault) { Icon(Icons.Default.Lock, contentDescription = "Safe Vault") }
                    IconButton(onClick = onOpenTools) { Icon(Icons.Default.Tune, contentDescription = "Alat & Produktivitas") }
                }
            )
        },
        floatingActionButton = {
            FloatingActionButton(onClick = onOpenTools, containerColor = KilatAccent, contentColor = Color(0xFF052E16)) {
                Icon(Icons.Default.AddComment, contentDescription = "Chat baru & alat")
            }
        }
    ) { pad ->
        Column(modifier = Modifier.fillMaxSize().padding(pad)) {
            OutlinedTextField(
                value = searchQuery,
                onValueChange = onSearchChange,
                placeholder = { Text("Cari chat & pesan (FTS5 offline)...") },
                leadingIcon = { Icon(Icons.Default.Search, contentDescription = null) },
                trailingIcon = {
                    if (searchQuery.isNotEmpty()) {
                        IconButton(onClick = { onSearchChange("") }) {
                            Icon(Icons.Default.Close, contentDescription = "Hapus pencarian")
                        }
                    }
                },
                singleLine = true,
                modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp)
            )
            Row(
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 2.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                listOf("all" to "Semua", "unread" to "Belum Dibaca", "groups" to "Grup", "archived" to "Arsip").forEach { (k, label) ->
                    FilterChip(selected = filterMode == k, onClick = { filterMode = k }, label = { Text(label, fontSize = 12.sp) })
                }
            }
            if (!errorText.isNullOrBlank()) {
                Text(errorText, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(horizontal = 14.dp, vertical = 4.dp))
            }
            if (filtered.isEmpty() && searchHits.isEmpty()) {
                Box(modifier = Modifier.fillMaxSize().padding(24.dp), contentAlignment = Alignment.Center) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Icon(Icons.Default.ChatBubbleOutline, contentDescription = null, modifier = Modifier.size(36.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text(
                            if (searchQuery.isNotBlank()) "Tidak ada chat atau pesan yang cocok."
                            else if (phase == "syncing") "Menyinkronkan percakapan..."
                            else "Belum ada percakapan. Tekan tombol + untuk mulai chat.",
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            textAlign = TextAlign.Center,
                            style = MaterialTheme.typography.bodySmall
                        )
                    }
                }
            } else {
                LazyColumn(modifier = Modifier.fillMaxSize()) {
                    items(filtered, key = { it.jid }) { chat ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .combinedClickable(
                                    onClick = { onSelectChat(chat) },
                                    onLongClick = { actionChat = chat }
                                )
                                .padding(horizontal = 14.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Box(
                                modifier = Modifier.size(44.dp).clip(CircleShape).background(MaterialTheme.colorScheme.primaryContainer),
                                contentAlignment = Alignment.Center
                            ) {
                                Text(chat.title.take(2).uppercase(), fontWeight = FontWeight.Bold, color = MaterialTheme.colorScheme.onPrimaryContainer)
                            }
                            Spacer(Modifier.width(12.dp))
                            Column(modifier = Modifier.weight(1f)) {
                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                    Text(chat.title, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                                    if (chat.pinned) Icon(Icons.Default.PushPin, contentDescription = null, modifier = Modifier.size(13.dp), tint = KilatAccent)
                                    if (chat.muted) Icon(Icons.Default.VolumeOff, contentDescription = null, modifier = Modifier.size(13.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                                    if (chat.locked) Icon(Icons.Default.Lock, contentDescription = null, modifier = Modifier.size(13.dp), tint = Color(0xFFFFA726))
                                }
                                Text(
                                    friendlyPreview(chat.lastPreview ?: "Percakapan E2EE"),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                            }
                            Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                if (chat.lastMessageAt > 0L) {
                                    Text(formatTime(chat.lastMessageAt), fontSize = 10.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                if (chat.unreadCount > 0L) {
                                    Badge(containerColor = KilatAccent, contentColor = Color(0xFF052E16)) { Text("${chat.unreadCount}") }
                                }
                            }
                        }
                        HorizontalDivider(thickness = 0.5.dp)
                    }

                    if (searchHits.isNotEmpty()) {
                        item {
                            Text(
                                "Hasil Pesan (${searchHits.size})",
                                style = MaterialTheme.typography.labelMedium,
                                color = KilatAccent,
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp)
                            )
                        }
                        items(searchHits, key = { "${it.chatJid}:${it.messageId}" }) { hit ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable {
                                        val match = chats.find { it.jid == hit.chatJid }
                                        if (match != null) onSelectChat(match)
                                    }
                                    .padding(horizontal = 14.dp, vertical = 8.dp)
                            ) {
                                Column(Modifier.weight(1f)) {
                                    Text(hit.chatTitle, fontWeight = FontWeight.SemiBold, fontSize = 13.sp)
                                    Text(hit.bodyText, style = MaterialTheme.typography.bodySmall, maxLines = 2, overflow = TextOverflow.Ellipsis, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                Text(formatTime(hit.timestamp), fontSize = 10.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            HorizontalDivider(thickness = 0.5.dp)
                        }
                    }
                }
            }
        }
    }

    actionChat?.let { target ->
        ChatActionsDialog(
            chat = target,
            onDismiss = { actionChat = null },
            onTogglePin = { onChatAction(target, "pin") },
            onToggleMute = { onChatAction(target, "mute") },
            onToggleArchive = { onChatAction(target, "archive") },
            onToggleUnread = { onChatAction(target, "unread") },
            onToggleLock = { onChatAction(target, "lock") },
            onOpenDossier = { onOpenDossier(target) }
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
private fun ChatDetailScreen(
    chat: WaChat,
    messages: List<WaMessage>,
    trust: CallerTrustReport?,
    streak: WaStreakInfo?,
    statusNotice: String?,
    onBack: () -> Unit,
    onOpenTogether: () -> Unit,
    onOpenDossier: () -> Unit,
    onLoadMedia: suspend (String) -> ByteArray?,
    onAnalyzeRisk: suspend (WaMessage) -> MessageRiskReport?,
    onSendText: (String, WaMessage?) -> Unit,
    onSendMedia: (String, String, ByteArray, String) -> Unit,
    onEditMessage: (WaMessage, String) -> Unit,
    onDeleteMessage: (WaMessage) -> Unit,
    onReact: (WaMessage, String) -> Unit,
    onSaveEvidence: (WaMessage) -> Unit,
    onAddPromise: (WaMessage) -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var draft by remember { mutableStateOf("") }
    var replyingTo by remember { mutableStateOf<WaMessage?>(null) }
    var editingMsg by remember { mutableStateOf<WaMessage?>(null) }
    var selectedMsg by remember { mutableStateOf<WaMessage?>(null) }
    var selectedRisk by remember { mutableStateOf<MessageRiskReport?>(null) }
    var zoomedBitmap by remember { mutableStateOf<Bitmap?>(null) }
    val thumbCache = remember(chat.jid) { mutableStateMapOf<String, Bitmap>() }
    val failedMedia = remember(chat.jid) { mutableStateMapOf<String, Boolean>() }

    val mediaPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        uri ?: return@rememberLauncherForActivityResult
        scope.launch {
            val picked = withContext(Dispatchers.IO) {
                runCatching {
                    val mime = context.contentResolver.getType(uri) ?: "application/octet-stream"
                    val name = queryFileName(context, uri) ?: "lampiran"
                    val bytes = context.contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: return@runCatching null
                    if (bytes.size > 50 * 1024 * 1024) return@runCatching null
                    Triple(name, mime, bytes)
                }.getOrNull()
            }
            if (picked != null) {
                onSendMedia(picked.first, picked.second, picked.third, draft.trim())
                draft = ""
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Kembali") }
                },
                title = {
                    Column(modifier = Modifier.clickable(onClick = onOpenDossier)) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(chat.title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f, fill = false))
                            if ((streak?.currentDays ?: 0U) > 0U) {
                                Surface(color = KilatAccentDark.copy(alpha = 0.5f), shape = RoundedCornerShape(999.dp)) {
                                    Text(
                                        "${streak?.currentDays}d",
                                        fontSize = 10.sp,
                                        color = KilatAccent,
                                        fontWeight = FontWeight.Bold,
                                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp)
                                    )
                                }
                            }
                        }
                        if (trust != null) {
                            Text(
                                "Cyber Shield: ${trust.score}/100 (${trust.level})",
                                style = MaterialTheme.typography.labelSmall,
                                color = when (trust.level) {
                                    "trusted" -> KilatAccent
                                    "danger" -> Color(0xFFEF5350)
                                    else -> Color(0xFFFFA726)
                                }
                            )
                        }
                    }
                },
                actions = {
                    IconButton(onClick = onOpenTogether) { Icon(Icons.Default.Favorite, contentDescription = "Kilat Together", tint = KilatPink) }
                    IconButton(onClick = onOpenDossier) { Icon(Icons.Default.Shield, contentDescription = "Info & Cyber Shield") }
                }
            )
        }
    ) { pad ->
        Column(modifier = Modifier.fillMaxSize().padding(pad).imePadding()) {
            statusNotice?.let {
                Surface(color = KilatAccentDark.copy(alpha = 0.45f), modifier = Modifier.fillMaxWidth()) {
                    Text(it, fontSize = 12.sp, color = KilatAccent, modifier = Modifier.padding(horizontal = 14.dp, vertical = 6.dp))
                }
            }
            LazyColumn(
                modifier = Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
                contentPadding = PaddingValues(vertical = 8.dp)
            ) {
                items(messages, key = { it.id }) { msg ->
                    val isMe = msg.isFromMe
                    val body = msg.deletedOriginalBody ?: msg.bodyText
                    val isImage = msg.mediaKind == "image" || msg.mediaKind == "sticker"
                    val cachedBmp = if (isImage) thumbCache[msg.id] else null

                    if (isImage && cachedBmp == null && failedMedia[msg.id] != true) {
                        LaunchedEffect(chat.jid, msg.id) {
                            val bytes = onLoadMedia(msg.id)
                            val bmp = bytes?.let { decodeSampledBitmap(it, 720) }
                            if (bmp != null) {
                                if (thumbCache.size >= 24) thumbCache.keys.firstOrNull()?.let { thumbCache.remove(it) }
                                thumbCache[msg.id] = bmp
                            } else {
                                failedMedia[msg.id] = true
                            }
                        }
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = if (isMe) Arrangement.End else Arrangement.Start
                    ) {
                        val isKilat = body.trim().startsWith("[KILAT:") && body.trim().endsWith("]")
                        val isBorderless = isImage && cachedBmp != null && body.isBlank() && msg.deletedOriginalBody == null
                        Column(horizontalAlignment = if (isMe) Alignment.End else Alignment.Start) {
                            Surface(
                                shape = RoundedCornerShape(14.dp),
                                color = when {
                                    isBorderless -> Color.Transparent
                                    isKilat -> KilatPink.copy(alpha = 0.16f)
                                    isMe -> MaterialTheme.colorScheme.secondary
                                    else -> MaterialTheme.colorScheme.surfaceVariant
                                },
                                modifier = Modifier
                                    .widthIn(max = 290.dp)
                                    .combinedClickable(
                                        onClick = {},
                                        onLongClick = {
                                            selectedMsg = msg
                                            scope.launch { selectedRisk = onAnalyzeRisk(msg) }
                                        }
                                    )
                            ) {
                                Column(
                                    modifier = if (isBorderless) Modifier.padding(2.dp)
                                    else Modifier.padding(horizontal = 12.dp, vertical = 8.dp)
                                ) {
                                    if (!msg.quotedText.isNullOrBlank()) {
                                        Surface(
                                            color = Color.Black.copy(alpha = 0.22f),
                                            shape = RoundedCornerShape(8.dp),
                                            modifier = Modifier.padding(bottom = 5.dp)
                                        ) {
                                            Text(
                                                "${msg.quotedSender?.ifBlank { "Balasan" } ?: "Balasan"}: ${msg.quotedText?.take(80)}",
                                                fontSize = 11.sp,
                                                maxLines = 2,
                                                overflow = TextOverflow.Ellipsis,
                                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)
                                            )
                                        }
                                    }
                                    if (msg.deletedOriginalBody != null) {
                                        Text("Anti-Delete Vault", fontSize = 10.sp, color = Color(0xFFFFB74D), fontWeight = FontWeight.SemiBold)
                                    }
                                    if (isImage) {
                                        if (cachedBmp != null) {
                                            Image(
                                                bitmap = cachedBmp.asImageBitmap(),
                                                contentDescription = "Preview gambar",
                                                modifier = Modifier
                                                    .widthIn(max = if (msg.mediaKind == "sticker") 160.dp else 250.dp)
                                                    .heightIn(max = 260.dp)
                                                    .clip(RoundedCornerShape(12.dp))
                                                    .clickable { zoomedBitmap = cachedBmp }
                                            )
                                            if (body.isNotBlank()) Spacer(Modifier.height(4.dp))
                                        } else if (failedMedia[msg.id] == true) {
                                            Text(if (msg.mediaKind == "sticker") "Stiker tidak tersedia" else "Gambar gagal dimuat", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                        } else {
                                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                                CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                                                Text(if (msg.mediaKind == "sticker") "Memuat stiker..." else "Memuat gambar...", fontSize = 12.sp)
                                            }
                                        }
                                    } else if (!msg.mediaKind.isNullOrBlank()) {
                                        Surface(color = Color.Black.copy(alpha = 0.2f), shape = RoundedCornerShape(6.dp)) {
                                            Text("${msg.mediaKind?.uppercase()}${msg.mediaFileName?.let { " · $it" } ?: ""}", fontSize = 11.sp, modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp))
                                        }
                                        if (body.isNotBlank()) Spacer(Modifier.height(4.dp))
                                    }
                                    if (body.isNotBlank()) {
                                        if (isKilat) {
                                            KilatSpecialCard(body)
                                        } else {
                                            Text(body, color = if (isMe) Color.White else MaterialTheme.colorScheme.onSurface, fontSize = 14.sp)
                                        }
                                    }
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                                        modifier = Modifier.padding(top = 2.dp)
                                    ) {
                                        Text(
                                            "${formatTime(msg.timestamp)}${if (msg.isEdited) " · diedit" else ""}",
                                            fontSize = 10.sp,
                                            color = if (isMe && !isKilat && !isBorderless) Color.White.copy(alpha = 0.72f)
                                            else MaterialTheme.colorScheme.onSurfaceVariant
                                        )
                                        if (isMe) {
                                            val tick = when (msg.status) {
                                                "read" -> "✓✓"
                                                "delivered" -> "✓✓"
                                                "sent" -> "✓"
                                                "failed" -> "!"
                                                else -> "…"
                                            }
                                            Text(
                                                tick,
                                                fontSize = 10.sp,
                                                color = if (msg.status == "read") Color(0xFF93C5FD) else Color.White.copy(alpha = 0.72f)
                                            )
                                        }
                                    }
                                }
                            }
                            if (msg.reactions.isNotEmpty()) {
                                Row(horizontalArrangement = Arrangement.spacedBy(4.dp), modifier = Modifier.padding(top = 2.dp)) {
                                    msg.reactions.forEach { rx ->
                                        Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(999.dp)) {
                                            Text(rx.emoji, fontSize = 12.sp, modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp))
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Reply / Edit banner
            val activeBanner = editingMsg ?: replyingTo
            if (activeBanner != null) {
                Surface(color = MaterialTheme.colorScheme.surfaceVariant, modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Column(Modifier.weight(1f)) {
                            Text(if (editingMsg != null) "Mengedit pesan" else "Membalas ${activeBanner.senderName.ifBlank { "pesan" }}", fontSize = 11.sp, color = KilatAccent, fontWeight = FontWeight.SemiBold)
                            Text(activeBanner.bodyText, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        IconButton(onClick = { replyingTo = null; editingMsg = null }) {
                            Icon(Icons.Default.Close, contentDescription = "Batal", modifier = Modifier.size(16.dp))
                        }
                    }
                }
            }

            Row(modifier = Modifier.fillMaxWidth().padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = { mediaPicker.launch(arrayOf("image/*", "*/*")) }) {
                    Icon(Icons.Default.AttachFile, contentDescription = "Lampirkan file")
                }
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it },
                    placeholder = { Text("Tulis pesan...") },
                    modifier = Modifier.weight(1f),
                    maxLines = 4
                )
                Spacer(Modifier.width(6.dp))
                IconButton(onClick = {
                    val clean = draft.trim()
                    if (clean.isNotEmpty()) {
                        val ed = editingMsg
                        val rp = replyingTo
                        draft = ""
                        editingMsg = null
                        replyingTo = null
                        if (ed != null) onEditMessage(ed, clean) else onSendText(clean, rp)
                    }
                }) {
                    Icon(Icons.AutoMirrored.Filled.Send, contentDescription = "Kirim", tint = KilatAccent)
                }
            }
        }
    }

    selectedMsg?.let { m ->
        MessageActionsDialog(
            msg = m,
            riskReport = selectedRisk,
            onDismiss = { selectedMsg = null; selectedRisk = null },
            onReact = { emoji -> onReact(m, emoji) },
            onReply = { editingMsg = null; replyingTo = m },
            onEdit = { replyingTo = null; editingMsg = m; draft = m.bodyText },
            onDelete = { onDeleteMessage(m) },
            onSaveEvidence = { onSaveEvidence(m) },
            onAddPromise = { onAddPromise(m) }
        )
    }

    zoomedBitmap?.let { bmp ->
        AlertDialog(
            onDismissRequest = { zoomedBitmap = null },
            confirmButton = { TextButton(onClick = { zoomedBitmap = null }) { Text("Tutup") } },
            text = {
                Image(
                    bitmap = bmp.asImageBitmap(),
                    contentDescription = "Gambar penuh",
                    modifier = Modifier.fillMaxWidth().heightIn(max = 460.dp).clip(RoundedCornerShape(10.dp))
                )
            }
        )
    }
}

@Composable
private fun KilatSpecialCard(raw: String) {
    val parts = raw.trim().removePrefix("[KILAT:").removeSuffix("]").split("|")
    val kind = parts.firstOrNull() ?: ""
    val icon = when (kind) {
        "MOOD" -> Icons.Default.Mood
        "EVENT" -> Icons.Default.Event
        "BUCKET" -> Icons.Default.Checklist
        "PING" -> Icons.Default.Favorite
        "SNAP_REQ" -> Icons.Default.CameraAlt
        else -> Icons.Default.AutoAwesome
    }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Icon(icon, contentDescription = null, tint = KilatPink, modifier = Modifier.size(18.dp))
        Text(friendlyPreview(raw), fontWeight = FontWeight.Medium, fontSize = 13.5.sp)
    }
}

private fun decodeSampledBitmap(bytes: ByteArray, maxDim: Int): Bitmap? = runCatching {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    var sample = 1
    while (bounds.outWidth / sample > maxDim || bounds.outHeight / sample > maxDim) sample *= 2
    val opts = BitmapFactory.Options().apply { inSampleSize = sample }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
}.getOrNull()

private fun queryFileName(context: android.content.Context, uri: Uri): String? = runCatching {
    context.contentResolver.query(uri, null, null, null, null)?.use { cursor ->
        val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
        if (idx >= 0 && cursor.moveToFirst()) cursor.getString(idx) else null
    }
}.getOrNull()

private fun normalizePhonePreview(raw: String): String {
    val digits = raw.filter { it.isDigit() }
    return if (digits.startsWith("08")) "628" + digits.removePrefix("08") else digits
}

private fun friendlyPhaseLabel(phase: String): String = when (phase) {
    "connected" -> "Terhubung · E2EE SQLCipher"
    "syncing" -> "Menyinkronkan chat..."
    "connecting" -> "Menghubungkan ke WhatsApp..."
    "qr_ready" -> "Kode QR siap dipindai"
    "pair_code_ready" -> "Kode tautan aktif"
    "qr_expired" -> "Kode QR kedaluwarsa"
    "logged_out" -> "Sesi terputus — silakan tautkan ulang"
    "error" -> "Terjadi kendala koneksi"
    else -> "Menunggu koneksi..."
}

private fun launchWhatsApp(context: android.content.Context) {
    val pm = context.packageManager
    val intent = pm.getLaunchIntentForPackage("com.whatsapp")
        ?: pm.getLaunchIntentForPackage("com.whatsapp.w4b")
    if (intent != null) {
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        runCatching { context.startActivity(intent) }
    }
}

private fun friendlyPreview(raw: String): String {
    val t = raw.trim()
    if (!t.startsWith("[KILAT:") || !t.endsWith("]")) return raw
    val parts = t.removePrefix("[KILAT:").removeSuffix("]").split("|")
    return when (parts.firstOrNull()) {
        "MOOD" -> "Mood: ${parts.getOrElse(2) { "Aktif" }}"
        "EVENT" -> "Countdown: ${parts.getOrElse(1) { "Momen" }} (${parts.getOrElse(2) { "" }})"
        "BUCKET" -> if (parts.getOrNull(1) == "ADD") "Bucket List: ${parts.getOrElse(3) { "" }}" else "Bucket List diperbarui"
        "PING" -> "Thinking of you"
        "SNAP_REQ" -> "Permintaan Live Snap"
        else -> "Kilat Sync"
    }
}

private fun formatTime(epochMs: Long): String {
    if (epochMs <= 0L) return ""
    return SimpleDateFormat("HH:mm", Locale.getDefault()).format(Date(epochMs))
}

private fun renderQrBitmap(payload: String, size: Int): Bitmap? = runCatching {
    val matrix = QRCodeWriter().encode(payload, BarcodeFormat.QR_CODE, size, size)
    val bmp = Bitmap.createBitmap(size, size, Bitmap.Config.RGB_565)
    for (x in 0 until size) {
        for (y in 0 until size) {
            bmp.setPixel(x, y, if (matrix[x, y]) android.graphics.Color.BLACK else android.graphics.Color.WHITE)
        }
    }
    bmp
}.getOrNull()
