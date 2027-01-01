package app.kilat.messenger

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
 * Supports guided 8-char phone pairing & QR linking, E2EE chat, Cyber Shield, Safe Vault, and Kilat Together cards.
 */
class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val dataDir = filesDir.resolve("kilat-default").apply { mkdirs() }.absolutePath
        setContent {
            MaterialTheme(colorScheme = darkColorScheme()) {
                KilatAndroidApp(dataDir = dataDir)
            }
        }
    }
}

private val KilatAccent = Color(0xFF10B981)
private val KilatAccentDark = Color(0xFF065F46)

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
    var phoneInput by remember { mutableStateOf("") }
    var initError by remember { mutableStateOf<String?>(null) }
    var pairError by remember { mutableStateOf<String?>(null) }
    var initAttempt by remember { mutableIntStateOf(0) }
    var isRequestingCode by remember { mutableStateOf(false) }
    var isRefreshingQr by remember { mutableStateOf(false) }
    var showVault by remember { mutableStateOf(false) }
    var vaultItems by remember { mutableStateOf<List<VaultItem>>(emptyList()) }
    var showTogether by remember { mutableStateOf(false) }
    var activeTrust by remember { mutableStateOf<CallerTrustReport?>(null) }

    // Keep loading indicators accurate as async Rust events arrive.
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

    // Bootstrap KilatClient + realtime update loop (retryable via initAttempt).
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
                                loadedClient.listWhatsappMessages(cur.jid, 50U, null)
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

    // Load messages & Cyber Shield trust when opening a chat
    LaunchedEffect(selectedChat?.jid) {
        val c = client ?: return@LaunchedEffect
        val chat = selectedChat ?: return@LaunchedEffect
        val loadedMsgs = withContext(Dispatchers.IO) {
            runCatching { c.listWhatsappMessages(chat.jid, 50U, null) }.getOrDefault(emptyList())
        }
        val trust = withContext(Dispatchers.IO) {
            runCatching { c.evaluateCallerTrust(chat.jid) }.getOrNull()
        }
        withContext(Dispatchers.IO) { runCatching { c.markWhatsappChatRead(chat.jid) } }
        val refreshedChats = withContext(Dispatchers.IO) {
            runCatching { c.listWhatsappChats() }.getOrDefault(chats)
        }
        messages = loadedMsgs
        activeTrust = trust
        chats = refreshedChats
    }

    val phase = snapshot?.phase ?: if (initError != null) "error" else "connecting"
    val isReady = phase == "connected" || (phase == "syncing" && chats.isNotEmpty())
    // Always preserve initError separately so tapping a button never hides the real root cause.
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
            onDismissError = {
                if (initError == null) pairError = null
            },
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

    if (showVault) {
        LaunchedEffect(Unit) {
            val c = client ?: return@LaunchedEffect
            val loaded = withContext(Dispatchers.IO) {
                runCatching { c.listVaultItems("all", "") }.getOrDefault(emptyList())
            }
            vaultItems = loaded
        }
        VaultScreen(items = vaultItems, onBack = { showVault = false })
        return
    }

    val currentChat = selectedChat
    if (currentChat != null) {
        ChatDetailScreen(
            chat = currentChat,
            messages = messages,
            trust = activeTrust,
            onBack = { selectedChat = null },
            onOpenTogether = { showTogether = true },
            onLoadMedia = { msgId ->
                val c = client ?: return@ChatDetailScreen null
                withContext(Dispatchers.IO) {
                    runCatching { c.downloadWhatsappMedia(currentChat.jid, msgId) }.getOrNull()
                }
            },
            onSendText = { text ->
                val c = client ?: return@ChatDetailScreen
                scope.launch {
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            c.sendWhatsappText(currentChat.jid, text)
                            Pair(
                                c.listWhatsappMessages(currentChat.jid, 50U, null),
                                c.listWhatsappChats()
                            )
                        }
                    }
                    res.onSuccess { (m, ch) ->
                        messages = m
                        chats = ch
                    }.onFailure { pairError = it.message }
                }
            }
        )
        if (showTogether) {
            KilatTogetherDialog(
                onDismiss = { showTogether = false },
                onSendToken = { token ->
                    val c = client ?: return@KilatTogetherDialog
                    showTogether = false
                    scope.launch {
                        val updated = withContext(Dispatchers.IO) {
                            runCatching {
                                c.sendWhatsappText(currentChat.jid, token)
                                c.listWhatsappMessages(currentChat.jid, 50U, null)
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
            searchQuery = searchQuery,
            phase = phase,
            errorText = visibleError,
            onSearchChange = { searchQuery = it },
            onSelectChat = { selectedChat = it },
            onOpenVault = { showVault = true },
            onRefresh = {
                val c = client ?: return@ChatListScreen
                scope.launch {
                    val refreshed = withContext(Dispatchers.IO) {
                        val ch = runCatching { c.listWhatsappChats() }.getOrDefault(chats)
                        val sn = runCatching { c.startWhatsapp(false) }.getOrNull()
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
    // 0 = Kode 8 Digit (default on phone), 1 = Scan QR (for linking from a second phone)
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

    LaunchedEffect(copiedNotice) {
        if (copiedNotice) {
            delay(2500L)
            copiedNotice = false
        }
    }

    LaunchedEffect(errorCopied) {
        if (errorCopied) {
            delay(2000L)
            errorCopied = false
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Box(
                            modifier = Modifier
                                .size(30.dp)
                                .clip(RoundedCornerShape(9.dp))
                                .background(KilatAccentDark),
                            contentAlignment = Alignment.Center
                        ) {
                            Icon(
                                Icons.Default.Bolt,
                                contentDescription = null,
                                tint = Color.White,
                                modifier = Modifier.size(18.dp)
                            )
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

            // Engine readiness pill
            Surface(
                tonalElevation = 1.dp,
                shape = RoundedCornerShape(999.dp)
            ) {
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

            // Phase banner while syncing after successful link
            if (phase == "syncing") {
                Surface(
                    tonalElevation = 3.dp,
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(
                        modifier = Modifier.padding(18.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Icon(
                            Icons.Default.CheckCircle,
                            contentDescription = null,
                            tint = KilatAccent,
                            modifier = Modifier.size(34.dp)
                        )
                        Text(
                            "Berhasil tertaut! Menyinkronkan chat...",
                            fontWeight = FontWeight.SemiBold
                        )
                        LinearProgressIndicator(
                            progress = { (snapshot?.syncProgress?.coerceIn(5, 100) ?: 5) / 100f },
                            modifier = Modifier.fillMaxWidth(),
                            color = KilatAccent
                        )
                        Text(
                            "${snapshot?.syncedChats ?: 0} percakapan telah dimuat",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                }
            }

            // Tab selector: Kode 8 Digit vs Scan QR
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

            // Visible error card for BOTH native init errors and Rust/WhatsApp errors
            if (!errorText.isNullOrBlank()) {
                Surface(
                    color = MaterialTheme.colorScheme.errorContainer,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(
                        modifier = Modifier.padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Row(
                            verticalAlignment = Alignment.Top,
                            horizontalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            Icon(
                                Icons.Default.ErrorOutline,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.error,
                                modifier = Modifier.size(20.dp)
                            )
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    if (hasInitError) "Gagal memulai Kilat di HP" else "Tautan belum berhasil",
                                    fontWeight = FontWeight.SemiBold,
                                    color = MaterialTheme.colorScheme.onErrorContainer,
                                    style = MaterialTheme.typography.labelLarge
                                )
                                Text(
                                    errorText,
                                    color = MaterialTheme.colorScheme.onErrorContainer,
                                    style = MaterialTheme.typography.bodySmall
                                )
                            }
                            if (!hasInitError) {
                                IconButton(onClick = onDismissError, modifier = Modifier.size(24.dp)) {
                                    Icon(
                                        Icons.Default.Close,
                                        contentDescription = "Tutup error",
                                        tint = MaterialTheme.colorScheme.onErrorContainer,
                                        modifier = Modifier.size(16.dp)
                                    )
                                }
                            }
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            if (hasInitError) {
                                Button(onClick = onRetryInit, modifier = Modifier.height(34.dp)) {
                                    Text("Coba Ulang", fontSize = 12.sp)
                                }
                            }
                            OutlinedButton(
                                onClick = {
                                    clipboard.setText(AnnotatedString(errorText))
                                    errorCopied = true
                                },
                                modifier = Modifier.height(34.dp)
                            ) {
                                Text(if (errorCopied) "Error Tersalin" else "Salin Error", fontSize = 12.sp)
                            }
                        }
                    }
                }
            }

            if (selectedTab == 0) {
                // TAB 0: 8-digit phone pair code (recommended for same phone)
                Surface(
                    tonalElevation = 2.dp,
                    shape = RoundedCornerShape(16.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp)
                    ) {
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
                                "Tips: Jika gagal / lama menghubungkan di HP yang sama, buka Kilat & WhatsApp berdampingan (Split Screen) atau atur Baterai Kilat → Tidak dibatasi agar koneksi tidak dibekukan Android saat Anda berpindah aplikasi.",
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
                                if (phoneInput.isNotBlank() && normalizedPhone.length >= 8) {
                                    Text("Akan dikirim sebagai: +$normalizedPhone")
                                } else {
                                    Text("Format Indonesia (08...) otomatis diubah ke +628...")
                                }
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
                                CircularProgressIndicator(
                                    modifier = Modifier.size(18.dp),
                                    strokeWidth = 2.dp,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                                Spacer(Modifier.width(10.dp))
                                Text("Menyiapkan Kilat...")
                            } else if (isRequestingCode) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(18.dp),
                                    strokeWidth = 2.dp,
                                    color = MaterialTheme.colorScheme.onPrimary
                                )
                                Spacer(Modifier.width(10.dp))
                                Text("Menghubungi WhatsApp...")
                            } else {
                                Text("Minta Kode Tautan 8 Digit", fontWeight = FontWeight.SemiBold)
                            }
                        }

                        val pairCode = snapshot?.pairCode?.takeIf { it.isNotBlank() }
                        if (pairCode != null) {
                            val remainSecs = ((snapshot.pairCodeExpiresAtMs - nowMs) / 1000L).coerceAtLeast(0L)
                            Surface(
                                color = KilatAccentDark.copy(alpha = 0.28f),
                                shape = RoundedCornerShape(14.dp),
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Column(
                                    modifier = Modifier.padding(16.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(10.dp)
                                ) {
                                    Text(
                                        "Masukkan kode ini di WhatsApp:",
                                        style = MaterialTheme.typography.labelMedium
                                    )
                                    Text(
                                        pairCode,
                                        fontSize = 30.sp,
                                        fontWeight = FontWeight.Bold,
                                        fontFamily = FontFamily.Monospace,
                                        letterSpacing = 2.sp
                                    )
                                    if (snapshot.pairCodeExpiresAtMs > 0L) {
                                        Text(
                                            if (remainSecs > 0L) "Berlaku $remainSecs detik lagi" else "Kode kedaluwarsa — minta kode baru",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = if (remainSecs > 15L) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.error
                                        )
                                    }
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                                    ) {
                                        OutlinedButton(
                                            onClick = {
                                                clipboard.setText(AnnotatedString(pairCode.replace("-", "")))
                                                copiedNotice = true
                                            },
                                            modifier = Modifier.weight(1f)
                                        ) {
                                            Icon(
                                                if (copiedNotice) Icons.Default.Check else Icons.Default.ContentCopy,
                                                contentDescription = null,
                                                modifier = Modifier.size(16.dp)
                                            )
                                            Spacer(Modifier.width(6.dp))
                                            Text(if (copiedNotice) "Tersalin!" else "Salin")
                                        }
                                        Button(
                                            onClick = { launchWhatsApp(context) },
                                            modifier = Modifier.weight(1f)
                                        ) {
                                            Icon(
                                                Icons.AutoMirrored.Filled.OpenInNew,
                                                contentDescription = null,
                                                modifier = Modifier.size(16.dp)
                                            )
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
                // TAB 1: QR Code pairing (for linking from another device)
                Surface(
                    tonalElevation = 2.dp,
                    shape = RoundedCornerShape(16.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp)
                    ) {
                        Column(
                            modifier = Modifier.fillMaxWidth(),
                            verticalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            Text("Cara scan QR dari HP lain:", fontWeight = FontWeight.SemiBold)
                            StepLine("1", "Buka WhatsApp di HP utama Anda.")
                            StepLine("2", "Pilih Pengaturan / menu ⋮ → Perangkat Tertaut.")
                            StepLine("3", "Ketuk Tautkan Perangkat lalu arahkan kamera ke QR ini.")
                        }

                        val qr = snapshot?.qrCode?.takeIf { it.isNotBlank() }
                        val qrRemain = if ((snapshot?.qrExpiresAtMs ?: 0L) > 0L) {
                            (((snapshot?.qrExpiresAtMs ?: 0L) - nowMs) / 1000L).coerceAtLeast(0L)
                        } else {
                            -1L
                        }

                        Box(
                            modifier = Modifier
                                .size(236.dp)
                                .clip(RoundedCornerShape(16.dp))
                                .background(Color.White)
                                .padding(10.dp),
                            contentAlignment = Alignment.Center
                        ) {
                            if (qr != null && phase != "qr_expired" && !isRefreshingQr) {
                                val bmp = remember(qr) { renderQrBitmap(qr, 512) }
                                if (bmp != null) {
                                    Image(
                                        bitmap = bmp.asImageBitmap(),
                                        contentDescription = "QR Pairing WhatsApp",
                                        modifier = Modifier.fillMaxSize()
                                    )
                                }
                            } else if (phase == "qr_expired" || phase == "error" || phase == "logged_out" || hasInitError) {
                                Column(
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    Icon(
                                        Icons.Default.Refresh,
                                        contentDescription = null,
                                        tint = KilatAccentDark,
                                        modifier = Modifier.size(34.dp)
                                    )
                                    Text(
                                        if (phase == "qr_expired") "QR kedaluwarsa" else "QR belum siap",
                                        color = Color.Black,
                                        fontWeight = FontWeight.SemiBold
                                    )
                                }
                            } else {
                                Column(
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    CircularProgressIndicator(color = KilatAccentDark)
                                    Text(
                                        "Menyiapkan QR...",
                                        color = Color.DarkGray,
                                        style = MaterialTheme.typography.bodySmall
                                    )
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
                            Text(
                                "Status: ${friendlyPhaseLabel(phase)}",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }

                        OutlinedButton(
                            onClick = if (hasInitError) onRetryInit else onRefreshQr,
                            enabled = !isRefreshingQr && (engineReady || hasInitError),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Icon(Icons.Default.Refresh, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(
                                when {
                                    hasInitError -> "Coba Ulang Mesin"
                                    isRefreshingQr -> "Memuat ulang..."
                                    else -> "Muat Ulang Kode QR"
                                }
                            )
                        }
                    }
                }
            }

            Spacer(Modifier.height(6.dp))
            Row(
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Icon(Icons.Default.Lock, contentDescription = null, modifier = Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(
                    "Signal E2EE · SQLCipher AES-256 · Tanpa Server Pihak Ketiga",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
            }
        }
    }
}

@Composable
private fun StepLine(number: String, text: String) {
    Row(
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        Box(
            modifier = Modifier
                .size(20.dp)
                .clip(CircleShape)
                .background(KilatAccentDark),
            contentAlignment = Alignment.Center
        ) {
            Text(number, fontSize = 11.sp, fontWeight = FontWeight.Bold, color = Color.White)
        }
        Text(
            text,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurface
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChatListScreen(
    chats: List<WaChat>,
    searchQuery: String,
    phase: String,
    errorText: String?,
    onSearchChange: (String) -> Unit,
    onSelectChat: (WaChat) -> Unit,
    onOpenVault: () -> Unit,
    onRefresh: () -> Unit
) {
    val filtered = remember(chats, searchQuery) {
        val q = searchQuery.trim().lowercase()
        if (q.isEmpty()) chats.filter { !it.archived }
        else chats.filter {
            it.title.lowercase().contains(q) || (it.lastPreview?.lowercase()?.contains(q) == true)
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
                    IconButton(onClick = onRefresh) {
                        Icon(Icons.Default.Refresh, contentDescription = "Segarkan chat")
                    }
                    IconButton(onClick = onOpenVault) {
                        Icon(Icons.Default.Lock, contentDescription = "Safe Vault")
                    }
                }
            )
        }
    ) { pad ->
        Column(modifier = Modifier.fillMaxSize().padding(pad)) {
            OutlinedTextField(
                value = searchQuery,
                onValueChange = onSearchChange,
                placeholder = { Text("Cari chat...") },
                leadingIcon = { Icon(Icons.Default.Search, contentDescription = null) },
                singleLine = true,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 6.dp)
            )
            if (!errorText.isNullOrBlank()) {
                Text(
                    errorText,
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 4.dp)
                )
            }
            if (filtered.isEmpty()) {
                Box(
                    modifier = Modifier.fillMaxSize().padding(24.dp),
                    contentAlignment = Alignment.Center
                ) {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Icon(
                            Icons.Default.ChatBubbleOutline,
                            contentDescription = null,
                            modifier = Modifier.size(36.dp),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        Text(
                            if (searchQuery.isNotBlank()) "Tidak ada chat yang cocok."
                            else if (phase == "syncing") "Menyinkronkan percakapan..."
                            else "Belum ada percakapan. Tekan segarkan jika chat belum muncul.",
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
                                .clickable { onSelectChat(chat) }
                                .padding(horizontal = 14.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(42.dp)
                                    .clip(CircleShape)
                                    .background(MaterialTheme.colorScheme.primaryContainer),
                                contentAlignment = Alignment.Center
                            ) {
                                Text(
                                    chat.title.take(2).uppercase(),
                                    fontWeight = FontWeight.SemiBold,
                                    color = MaterialTheme.colorScheme.onPrimaryContainer
                                )
                            }
                            Spacer(Modifier.width(12.dp))
                            Column(modifier = Modifier.weight(1f)) {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(
                                        chat.title,
                                        fontWeight = FontWeight.SemiBold,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f, fill = false)
                                    )
                                    if (chat.pinned) {
                                        Spacer(Modifier.width(4.dp))
                                        Icon(Icons.Default.PushPin, contentDescription = null, modifier = Modifier.size(13.dp))
                                    }
                                }
                                Text(
                                    friendlyPreview(chat.lastPreview ?: "Percakapan E2EE"),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                            }
                            if (chat.unreadCount > 0L) {
                                Badge { Text("${chat.unreadCount}") }
                            }
                        }
                        HorizontalDivider(thickness = 0.5.dp)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChatDetailScreen(
    chat: WaChat,
    messages: List<WaMessage>,
    trust: CallerTrustReport?,
    onBack: () -> Unit,
    onOpenTogether: () -> Unit,
    onLoadMedia: suspend (String) -> ByteArray?,
    onSendText: (String) -> Unit
) {
    var draft by remember { mutableStateOf("") }
    var zoomedBitmap by remember { mutableStateOf<Bitmap?>(null) }
    val thumbCache = remember(chat.jid) { mutableStateMapOf<String, Bitmap>() }
    val failedMedia = remember(chat.jid) { mutableStateMapOf<String, Boolean>() }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Kembali")
                    }
                },
                title = {
                    Column {
                        Text(chat.title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontSize = 16.sp)
                        if (trust != null) {
                            Text(
                                "Cyber Shield: ${trust.score}/100 (${trust.level})",
                                style = MaterialTheme.typography.labelSmall,
                                color = when (trust.level) {
                                    "trusted" -> Color(0xFF4CAF50)
                                    "danger" -> Color(0xFFEF5350)
                                    else -> Color(0xFFFFA726)
                                }
                            )
                        }
                    }
                },
                actions = {
                    IconButton(onClick = onOpenTogether) {
                        Icon(Icons.Default.Favorite, contentDescription = "Kilat Together", tint = Color(0xFFEC407A))
                    }
                }
            )
        }
    ) { pad ->
        Column(modifier = Modifier.fillMaxSize().padding(pad).imePadding()) {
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
                                if (thumbCache.size >= 24) {
                                    thumbCache.keys.firstOrNull()?.let { thumbCache.remove(it) }
                                }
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
                        Surface(
                            shape = RoundedCornerShape(14.dp),
                            color = when {
                                isBorderless -> Color.Transparent
                                isKilat -> Color(0x33EC407A)
                                isMe -> MaterialTheme.colorScheme.primary
                                else -> MaterialTheme.colorScheme.surfaceVariant
                            },
                            modifier = Modifier.widthIn(max = 290.dp)
                        ) {
                            Column(
                                modifier = if (isBorderless) Modifier.padding(2.dp)
                                else Modifier.padding(horizontal = 12.dp, vertical = 8.dp)
                            ) {
                                if (msg.deletedOriginalBody != null) {
                                    Text(
                                        "Anti-Delete Vault",
                                        fontSize = 10.sp,
                                        color = Color(0xFFFFB74D),
                                        fontWeight = FontWeight.SemiBold
                                    )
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
                                        Text(
                                            if (msg.mediaKind == "sticker") "Stiker tidak tersedia" else "Gambar gagal dimuat",
                                            fontSize = 12.sp,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant
                                        )
                                    } else {
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                                        ) {
                                            CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                                            Text(
                                                if (msg.mediaKind == "sticker") "Memuat stiker..." else "Memuat gambar...",
                                                fontSize = 12.sp
                                            )
                                        }
                                    }
                                } else if (!msg.mediaKind.isNullOrBlank()) {
                                    Surface(
                                        color = Color.Black.copy(alpha = 0.2f),
                                        shape = RoundedCornerShape(6.dp)
                                    ) {
                                        Text(
                                            "${msg.mediaKind?.uppercase()}${msg.mediaFileName?.let { " · $it" } ?: ""}",
                                            fontSize = 11.sp,
                                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                                        )
                                    }
                                    if (body.isNotBlank()) Spacer(Modifier.height(4.dp))
                                }
                                if (body.isNotBlank()) {
                                    Text(
                                        if (isKilat) friendlyPreview(body) else body,
                                        color = if (isMe && !isKilat) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface,
                                        fontSize = 14.sp
                                    )
                                }
                                Text(
                                    formatTime(msg.timestamp),
                                    fontSize = 10.sp,
                                    color = if (isMe && !isKilat && !isBorderless) MaterialTheme.colorScheme.onPrimary.copy(alpha = 0.7f)
                                    else MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        }
                    }
                }
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(8.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it },
                    placeholder = { Text("Tulis pesan...") },
                    modifier = Modifier.weight(1f),
                    maxLines = 4
                )
                Spacer(Modifier.width(8.dp))
                IconButton(
                    onClick = {
                        val clean = draft.trim()
                        if (clean.isNotEmpty()) {
                            draft = ""
                            onSendText(clean)
                        }
                    }
                ) {
                    Icon(Icons.AutoMirrored.Filled.Send, contentDescription = "Kirim")
                }
            }
        }
    }

    zoomedBitmap?.let { bmp ->
        AlertDialog(
            onDismissRequest = { zoomedBitmap = null },
            confirmButton = { TextButton(onClick = { zoomedBitmap = null }) { Text("Tutup") } },
            text = {
                Image(
                    bitmap = bmp.asImageBitmap(),
                    contentDescription = "Gambar penuh",
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 460.dp)
                        .clip(RoundedCornerShape(10.dp))
                )
            }
        )
    }
}

private fun decodeSampledBitmap(bytes: ByteArray, maxDim: Int): Bitmap? = runCatching {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    var sample = 1
    while (bounds.outWidth / sample > maxDim || bounds.outHeight / sample > maxDim) {
        sample *= 2
    }
    val opts = BitmapFactory.Options().apply { inSampleSize = sample }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
}.getOrNull()

@Composable
private fun KilatTogetherDialog(
    onDismiss: () -> Unit,
    onSendToken: (String) -> Unit
) {
    var bucketText by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Kilat Together") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(
                    onClick = { onSendToken("[KILAT:PING]") },
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Kirim Gentle Ping (Thinking of you)") }

                Button(
                    onClick = {
                        val exp = System.currentTimeMillis() + 6L * 3_600_000L
                        onSendToken("[KILAT:MOOD|heart.fill|Kangen|$exp]")
                    },
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Mood: Kangen") }

                Button(
                    onClick = { onSendToken("[KILAT:SNAP_REQ]") },
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Minta Live Snap") }

                OutlinedTextField(
                    value = bucketText,
                    onValueChange = { bucketText = it },
                    label = { Text("Tambah Bucket List") },
                    singleLine = true
                )
                Button(
                    onClick = {
                        val clean = bucketText.trim().replace("|", " ")
                        if (clean.isNotEmpty()) {
                            val id = UUID.randomUUID().toString().take(8)
                            onSendToken("[KILAT:BUCKET|ADD|$id|$clean]")
                        }
                    },
                    enabled = bucketText.isNotBlank(),
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Kirim ke Bucket List") }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text("Tutup") } }
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun VaultScreen(items: List<VaultItem>, onBack: () -> Unit) {
    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Kembali")
                    }
                },
                title = { Text("Safe Vault") }
            )
        }
    ) { pad ->
        if (items.isEmpty()) {
            Box(Modifier.fillMaxSize().padding(pad), contentAlignment = Alignment.Center) {
                Text("Belum ada item di Safe Vault.")
            }
        } else {
            LazyColumn(
                modifier = Modifier.fillMaxSize().padding(pad).padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                items(items) { it ->
                    Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(10.dp), modifier = Modifier.fillMaxWidth()) {
                        Column(Modifier.padding(12.dp)) {
                            Text("${it.chatTitle} · ${it.tag}", fontWeight = FontWeight.SemiBold, fontSize = 13.sp)
                            Text(
                                it.originalText.ifBlank { it.currentText },
                                style = MaterialTheme.typography.bodySmall
                            )
                        }
                    }
                }
            }
        }
    }
}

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
        "EVENT" -> "Tanggal: ${parts.getOrElse(1) { "Momen" }} (${parts.getOrElse(2) { "" }})"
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
