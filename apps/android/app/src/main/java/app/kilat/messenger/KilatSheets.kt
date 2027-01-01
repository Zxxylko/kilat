package app.kilat.messenger

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.material.icons.automirrored.filled.Logout
import androidx.compose.material.icons.automirrored.filled.Reply
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.kilat_core.*
import java.text.SimpleDateFormat
import java.util.*

private val SheetAccent = Color(0xFF10B981)
private val SheetPink = Color(0xFFEC4899)
private val SheetDanger = Color(0xFFEF5350)
private val SheetWarn = Color(0xFFFFA726)

@Composable
internal fun ChatActionsDialog(
    chat: WaChat,
    onDismiss: () -> Unit,
    onTogglePin: () -> Unit,
    onToggleMute: () -> Unit,
    onToggleArchive: () -> Unit,
    onToggleUnread: () -> Unit,
    onToggleLock: () -> Unit,
    onOpenDossier: () -> Unit
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(chat.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                ActionRow(Icons.Default.PushPin, if (chat.pinned) "Lepas sematan" else "Sematkan chat") { onTogglePin(); onDismiss() }
                ActionRow(if (chat.muted) Icons.Default.VolumeUp else Icons.Default.VolumeOff, if (chat.muted) "Bunyikan notifikasi" else "Bisukan chat") { onToggleMute(); onDismiss() }
                ActionRow(Icons.Default.Archive, if (chat.archived) "Keluarkan dari arsip" else "Arsipkan chat") { onToggleArchive(); onDismiss() }
                ActionRow(Icons.Default.MarkChatUnread, "Tandai belum dibaca") { onToggleUnread(); onDismiss() }
                ActionRow(if (chat.locked) Icons.Default.LockOpen else Icons.Default.Lock, if (chat.locked) "Buka kunci chat" else "Kunci chat") { onToggleLock(); onDismiss() }
                HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
                ActionRow(Icons.Default.Shield, "Cyber Shield & Info Kontak") { onOpenDossier(); onDismiss() }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text("Tutup") } }
    )
}

@Composable
internal fun MessageActionsDialog(
    msg: WaMessage,
    riskReport: MessageRiskReport?,
    onDismiss: () -> Unit,
    onReact: (String) -> Unit,
    onReply: () -> Unit,
    onEdit: () -> Unit,
    onDelete: () -> Unit,
    onSaveEvidence: () -> Unit,
    onAddPromise: () -> Unit
) {
    val quickEmojis = listOf("👍", "❤️", "😂", "😮", "😢", "🙏")
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Aksi Pesan", fontSize = 16.sp) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    quickEmojis.forEach { emoji ->
                        Surface(
                            tonalElevation = 3.dp,
                            shape = CircleShape,
                            modifier = Modifier.clickable { onReact(emoji); onDismiss() }
                        ) {
                            Text(emoji, fontSize = 20.sp, modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp))
                        }
                    }
                }
                if (riskReport != null && riskReport.level != "none") {
                    Surface(
                        color = if (riskReport.level == "scam_high") SheetDanger.copy(alpha = 0.2f) else SheetWarn.copy(alpha = 0.2f),
                        shape = RoundedCornerShape(10.dp),
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Column(Modifier.padding(10.dp)) {
                            Text(
                                "Cyber Shield: ${riskReport.label} (${riskReport.score}/100)",
                                fontWeight = FontWeight.SemiBold,
                                fontSize = 12.sp,
                                color = if (riskReport.level == "scam_high") SheetDanger else SheetWarn
                            )
                            if (riskReport.triggers.isNotEmpty()) {
                                Text(riskReport.triggers.joinToString(", "), fontSize = 11.sp)
                            }
                        }
                    }
                }
                ActionRow(Icons.AutoMirrored.Filled.Reply, "Balas pesan") { onReply(); onDismiss() }
                if (msg.isFromMe && msg.mediaKind == null && msg.deletedOriginalBody == null) {
                    ActionRow(Icons.Default.Edit, "Edit pesan") { onEdit(); onDismiss() }
                    ActionRow(Icons.Default.Delete, "Tarik / hapus pesan") { onDelete(); onDismiss() }
                }
                ActionRow(Icons.Default.BookmarkAdd, "Simpan ke Evidence Vault") { onSaveEvidence(); onDismiss() }
                if (msg.bodyText.isNotBlank()) {
                    ActionRow(Icons.Default.TaskAlt, "Catat ke Radar Janji") { onAddPromise(); onDismiss() }
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text("Tutup") } }
    )
}

@Composable
private fun ActionRow(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    label: String,
    onClick: () -> Unit
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(8.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = 8.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Icon(icon, contentDescription = null, modifier = Modifier.size(19.dp))
        Text(label, style = MaterialTheme.typography.bodyMedium)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ContactDossierScreen(
    client: KilatClient,
    chat: WaChat,
    onBack: () -> Unit
) {
    val scope = rememberCoroutineScope()
    var trust by remember { mutableStateOf<CallerTrustReport?>(null) }
    var dossier by remember { mutableStateOf<SenderDossier?>(null) }
    var streak by remember { mutableStateOf<WaStreakInfo?>(null) }
    var memory by remember { mutableStateOf<WaMemoryCard?>(null) }
    var onThisDay by remember { mutableStateOf<List<WaMessage>>(emptyList()) }
    var contactName by remember { mutableStateOf(chat.title) }
    var noteDraft by remember { mutableStateOf("") }
    var safeWord by remember { mutableStateOf("") }
    var notice by remember { mutableStateOf<String?>(null) }

    suspend fun reload() {
        val tz = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 1000L
        withContext(Dispatchers.IO) {
            trust = runCatching { client.evaluateCallerTrust(chat.jid) }.getOrNull()
            dossier = runCatching { client.getSenderDossier(chat.jid) }.getOrNull()
            streak = runCatching { client.getWhatsappStreak(chat.jid, tz) }.getOrNull()
            memory = runCatching { client.getWhatsappMemoryCard(chat.jid) }.getOrNull()
            onThisDay = runCatching { client.getWhatsappOnThisDay(chat.jid) }.getOrDefault(emptyList())
        }
        memory?.let {
            if (it.fullName.isNotBlank()) contactName = it.fullName
            noteDraft = it.privateNote
        }
        trust?.let { safeWord = it.safeWordHint }
    }

    LaunchedEffect(chat.jid) { reload() }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Kembali")
                    }
                },
                title = { Text("Info & Cyber Shield", fontWeight = FontWeight.SemiBold) }
            )
        }
    ) { pad ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(pad)
                .verticalScroll(rememberScrollState())
                .padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            notice?.let { msg ->
                Surface(color = SheetAccent.copy(alpha = 0.2f), shape = RoundedCornerShape(10.dp), modifier = Modifier.fillMaxWidth()) {
                    Text(msg, modifier = Modifier.padding(10.dp), fontSize = 12.sp, color = SheetAccent)
                }
            }

            // Cyber Shield card
            trust?.let { t ->
                val badgeColor = when (t.level) {
                    "trusted" -> SheetAccent
                    "danger" -> SheetDanger
                    else -> SheetWarn
                }
                Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(14.dp), modifier = Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Icon(Icons.Default.Shield, contentDescription = null, tint = badgeColor)
                            Text("Skor Kepercayaan: ${t.score}/100 (${t.level.uppercase()})", fontWeight = FontWeight.Bold, color = badgeColor)
                        }
                        t.reasons.forEach { r -> Text("· $r", style = MaterialTheme.typography.bodySmall) }
                        if (t.mutualGroupNames.isNotEmpty()) {
                            Text("Grup bersama: ${t.mutualGroupNames.joinToString(", ")}", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        OutlinedTextField(
                            value = safeWord,
                            onValueChange = { safeWord = it },
                            label = { Text("Petunjuk kata sandi darurat") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth()
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(
                                onClick = {
                                    scope.launch {
                                        withContext(Dispatchers.IO) {
                                            if (t.isInnerCircle) client.removeInnerCircle(chat.jid)
                                            else client.setInnerCircle(chat.jid, safeWord.trim(), "")
                                        }
                                        notice = if (t.isInnerCircle) "Dihapus dari Lingkaran Dalam" else "Ditambahkan ke Lingkaran Dalam"
                                        reload()
                                    }
                                },
                                modifier = Modifier.weight(1f)
                            ) { Text(if (t.isInnerCircle) "Hapus VIP" else "Lingkaran Dalam", fontSize = 12.sp) }
                            OutlinedButton(
                                onClick = {
                                    scope.launch {
                                        withContext(Dispatchers.IO) {
                                            if (t.isWatchlisted) client.removeWatchlist(chat.jid)
                                            else client.flagWatchlist(chat.jid, "Ditandai dari Android")
                                        }
                                        notice = if (t.isWatchlisted) "Dihapus dari Watchlist" else "Masuk Watchlist Waspada"
                                        reload()
                                    }
                                },
                                modifier = Modifier.weight(1f)
                            ) { Text(if (t.isWatchlisted) "Hapus Waspada" else "Watchlist", fontSize = 12.sp) }
                        }
                    }
                }
            }

            // Streak card
            streak?.let { s ->
                Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(14.dp), modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier.padding(14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Column {
                            Text("Streak 2 Arah", fontWeight = FontWeight.SemiBold)
                            Text("Terbaik: ${s.bestDays} hari · Total aktif: ${s.totalDays} hari", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        Text(
                            "${s.currentDays} hari",
                            fontWeight = FontWeight.Bold,
                            fontSize = 18.sp,
                            color = if (s.atRisk) SheetWarn else SheetAccent
                        )
                    }
                }
            }

            // Save contact & private memory note
            Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(14.dp), modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("Kontak & Catatan Pribadi (SQLCipher)", fontWeight = FontWeight.SemiBold)
                    OutlinedTextField(
                        value = contactName,
                        onValueChange = { contactName = it },
                        label = { Text("Nama kontak") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    Button(
                        onClick = {
                            scope.launch {
                                val res = withContext(Dispatchers.IO) {
                                    runCatching { client.saveWhatsappContact(chat.jid, contactName.trim()) }
                                }
                                notice = res.fold(
                                    onSuccess = { synced -> if (synced) "Tersimpan lokal & disinkron ke kontak HP" else "Tersimpan di penyimpanan lokal" },
                                    onFailure = { it.message ?: "Gagal menyimpan kontak" }
                                )
                                reload()
                            }
                        },
                        enabled = contactName.isNotBlank(),
                        modifier = Modifier.fillMaxWidth()
                    ) { Text("Simpan Nama Kontak") }

                    OutlinedTextField(
                        value = noteDraft,
                        onValueChange = { noteDraft = it },
                        label = { Text("Catatan pribadi terenkripsi") },
                        maxLines = 3,
                        modifier = Modifier.fillMaxWidth()
                    )
                    OutlinedButton(
                        onClick = {
                            scope.launch {
                                withContext(Dispatchers.IO) {
                                    runCatching { client.saveWhatsappMemoryNote(chat.jid, noteDraft.trim(), true) }
                                }
                                notice = "Catatan pribadi tersimpan"
                            }
                        },
                        modifier = Modifier.fillMaxWidth()
                    ) { Text("Simpan Catatan") }
                }
            }

            // Sender Dossier summary
            dossier?.let { d ->
                Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(14.dp), modifier = Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text("Dossier Pengirim", fontWeight = FontWeight.SemiBold)
                        Text("Asal kode negara: ${d.countryHint}", style = MaterialTheme.typography.bodySmall)
                        Text("Total pesan: ${d.totalMessages} (Masuk: ${d.incomingMessages} · Keluar: ${d.outgoingMessages})", style = MaterialTheme.typography.bodySmall)
                        Text("Dihapus: ${d.deletedCount} · Diedit: ${d.editedCount} · Link: ${d.linkCount}", style = MaterialTheme.typography.bodySmall)
                    }
                }
            }

            if (onThisDay.isNotEmpty()) {
                Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(14.dp), modifier = Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text("Kenangan Hari Ini (${onThisDay.size})", fontWeight = FontWeight.SemiBold)
                        onThisDay.take(3).forEach { m ->
                            Text("· ${m.bodyText.take(120)}", style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SafeVaultScreen(
    client: KilatClient,
    onBack: () -> Unit
) {
    val scope = rememberCoroutineScope()
    var filter by remember { mutableStateOf("all") }
    var query by remember { mutableStateOf("") }
    var items by remember { mutableStateOf<List<VaultItem>>(emptyList()) }
    var notice by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(filter, query) {
        items = withContext(Dispatchers.IO) {
            runCatching { client.listVaultItems(filter, query) }.getOrDefault(emptyList())
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Kembali")
                    }
                },
                title = { Text("Safe Vault (${items.size})", fontWeight = FontWeight.SemiBold) },
                actions = {
                    IconButton(onClick = {
                        scope.launch {
                            val removed = withContext(Dispatchers.IO) {
                                runCatching { client.pruneVaultOlderThan(30L) }.getOrDefault(0U)
                            }
                            notice = "Membersihkan $removed item lama (>30 hari)"
                            items = withContext(Dispatchers.IO) {
                                runCatching { client.listVaultItems(filter, query) }.getOrDefault(emptyList())
                            }
                        }
                    }) {
                        Icon(Icons.Default.CleaningServices, contentDescription = "Bersihkan >30 hari")
                    }
                }
            )
        }
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad)) {
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                placeholder = { Text("Cari di Safe Vault...") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp)
            )
            Row(
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                listOf("all" to "Semua", "deleted" to "Anti-Delete", "edited" to "Edit", "evidence" to "Bukti").forEach { (k, label) ->
                    FilterChip(selected = filter == k, onClick = { filter = k }, label = { Text(label) })
                }
            }
            notice?.let {
                Text(it, color = SheetAccent, fontSize = 12.sp, modifier = Modifier.padding(horizontal = 14.dp, vertical = 4.dp))
            }
            if (items.isEmpty()) {
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    Text("Belum ada item di kategori ini.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            } else {
                LazyColumn(
                    modifier = Modifier.fillMaxSize().padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    items(items) { v ->
                        Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(12.dp), modifier = Modifier.fillMaxWidth()) {
                            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                                    Text(v.chatTitle, fontWeight = FontWeight.SemiBold, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    Text(v.tag.ifBlank { v.kind }.uppercase(), fontSize = 10.sp, color = SheetWarn, fontWeight = FontWeight.Bold)
                                }
                                if (v.originalText.isNotBlank()) {
                                    Text(v.originalText, style = MaterialTheme.typography.bodySmall)
                                }
                                if (v.currentText.isNotBlank() && v.currentText != v.originalText) {
                                    Text("Versi baru: ${v.currentText}", fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                v.mediaFileName?.let {
                                    Text("Lampiran: $it (${v.mediaKind ?: "media"})", fontSize = 11.sp, color = SheetAccent)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ToolsHubScreen(
    client: KilatClient,
    chats: List<WaChat>,
    onBack: () -> Unit,
    onOpenChat: (WaChat) -> Unit,
    onLoggedOut: () -> Unit
) {
    val scope = rememberCoroutineScope()
    var tab by remember { mutableIntStateOf(0) }
    var promises by remember { mutableStateOf<List<WaPromiseItem>>(emptyList()) }
    var scheduled by remember { mutableStateOf<List<WaScheduledMessage>>(emptyList()) }
    var streaks by remember { mutableStateOf<List<WaStreakInfo>>(emptyList()) }
    var urlInput by remember { mutableStateOf("") }
    var urlReport by remember { mutableStateOf<LinkXRayReport?>(null) }
    var newPhone by remember { mutableStateOf("") }
    var notice by remember { mutableStateOf<String?>(null) }

    suspend fun loadData() {
        val tz = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 1000L
        withContext(Dispatchers.IO) {
            promises = runCatching { client.listWhatsappPromises() }.getOrDefault(emptyList())
            scheduled = runCatching { client.listScheduledWhatsappMessages() }.getOrDefault(emptyList())
            streaks = runCatching { client.listWhatsappStreaks(tz) }.getOrDefault(emptyList())
        }
    }

    LaunchedEffect(Unit) { loadData() }

    val chatTitleMap = remember(chats) { chats.associate { it.jid to it.title } }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Kembali")
                    }
                },
                title = { Text("Alat & Produktivitas", fontWeight = FontWeight.SemiBold) },
                actions = {
                    IconButton(onClick = {
                        scope.launch {
                            withContext(Dispatchers.IO) { runCatching { client.logoutWhatsapp() } }
                            onLoggedOut()
                        }
                    }) {
                        Icon(Icons.AutoMirrored.Filled.Logout, contentDescription = "Putuskan sesi")
                    }
                }
            )
        }
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad)) {
            Row(
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                listOf("Radar Janji", "Terjadwal", "Streak", "Link X-Ray", "Chat Baru").forEachIndexed { idx, label ->
                    FilterChip(selected = tab == idx, onClick = { tab = idx }, label = { Text(label) })
                }
            }
            notice?.let { Text(it, color = SheetAccent, fontSize = 12.sp, modifier = Modifier.padding(horizontal = 14.dp, vertical = 4.dp)) }

            when (tab) {
                0 -> LazyColumn(Modifier.fillMaxSize().padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (promises.isEmpty()) item { Text("Belum ada janji / pengingat.", color = MaterialTheme.colorScheme.onSurfaceVariant) }
                    items(promises, key = { it.id }) { p ->
                        Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(10.dp), modifier = Modifier.fillMaxWidth()) {
                            Row(Modifier.padding(10.dp), verticalAlignment = Alignment.CenterVertically) {
                                Checkbox(
                                    checked = p.done,
                                    onCheckedChange = { done ->
                                        scope.launch {
                                            withContext(Dispatchers.IO) { runCatching { client.toggleWhatsappPromise(p.id, done) } }
                                            loadData()
                                        }
                                    }
                                )
                                Column(Modifier.weight(1f)) {
                                    Text(p.summary, fontWeight = FontWeight.Medium)
                                    Text("${p.chatTitle} ${if (p.dueHint.isNotBlank()) "· ${p.dueHint}" else ""}", fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                IconButton(onClick = {
                                    scope.launch {
                                        withContext(Dispatchers.IO) { runCatching { client.deleteWhatsappPromise(p.id) } }
                                        loadData()
                                    }
                                }) { Icon(Icons.Default.Delete, contentDescription = "Hapus", modifier = Modifier.size(18.dp)) }
                            }
                        }
                    }
                }
                1 -> LazyColumn(Modifier.fillMaxSize().padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (scheduled.isEmpty()) item { Text("Belum ada pesan terjadwal.", color = MaterialTheme.colorScheme.onSurfaceVariant) }
                    items(scheduled, key = { it.id }) { s ->
                        Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(10.dp), modifier = Modifier.fillMaxWidth()) {
                            Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
                                Column(Modifier.weight(1f)) {
                                    Text(s.chatTitle, fontWeight = FontWeight.SemiBold, fontSize = 13.sp)
                                    Text(s.bodyText, style = MaterialTheme.typography.bodySmall)
                                    Text("${formatDateShort(s.sendAtMs)} · ${s.status}", fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                IconButton(onClick = {
                                    scope.launch {
                                        withContext(Dispatchers.IO) { runCatching { client.cancelScheduledWhatsappMessage(s.id) } }
                                        loadData()
                                    }
                                }) { Icon(Icons.Default.Close, contentDescription = "Batalkan") }
                            }
                        }
                    }
                }
                2 -> LazyColumn(Modifier.fillMaxSize().padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (streaks.isEmpty()) item { Text("Belum ada streak 2 arah aktif.", color = MaterialTheme.colorScheme.onSurfaceVariant) }
                    items(streaks, key = { it.chatJid }) { st ->
                        Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(10.dp), modifier = Modifier.fillMaxWidth()) {
                            Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                                Column(Modifier.weight(1f)) {
                                    Text(chatTitleMap[st.chatJid] ?: st.chatJid, fontWeight = FontWeight.SemiBold)
                                    Text("Terbaik ${st.bestDays} hari · Total ${st.totalDays} hari", fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                Text("${st.currentDays}d", fontWeight = FontWeight.Bold, color = if (st.atRisk) SheetWarn else SheetAccent, fontSize = 18.sp)
                            }
                        }
                    }
                }
                3 -> Column(Modifier.fillMaxSize().padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text("Periksa tautan mencurigakan secara offline sebelum dibuka.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    OutlinedTextField(
                        value = urlInput,
                        onValueChange = { urlInput = it },
                        label = { Text("Tempel URL (https://...)") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    Button(
                        onClick = {
                            scope.launch {
                                urlReport = withContext(Dispatchers.IO) {
                                    runCatching { client.inspectUrlOffline(urlInput.trim()) }.getOrNull()
                                }
                            }
                        },
                        enabled = urlInput.isNotBlank(),
                        modifier = Modifier.fillMaxWidth()
                    ) { Text("Periksa Offline") }
                    urlReport?.let { r ->
                        Surface(
                            color = (if (r.isSuspicious) SheetDanger else SheetAccent).copy(alpha = 0.16f),
                            shape = RoundedCornerShape(12.dp),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(
                                    if (r.isSuspicious) "Tautan Mencurigakan!" else "Tampak Aman",
                                    fontWeight = FontWeight.Bold,
                                    color = if (r.isSuspicious) SheetDanger else SheetAccent
                                )
                                Text("Host: ${r.host} · HTTPS: ${if (r.isHttps) "Ya" else "Tidak"}", fontSize = 12.sp)
                                r.flags.forEach { f -> Text("· $f", fontSize = 11.sp) }
                            }
                        }
                    }
                }
                4 -> Column(Modifier.fillMaxSize().padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text("Mulai percakapan baru tanpa harus simpan nomor dulu.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    OutlinedTextField(
                        value = newPhone,
                        onValueChange = { newPhone = it },
                        label = { Text("Nomor WhatsApp (mis. 0812...)") },
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Phone),
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    Button(
                        onClick = {
                            scope.launch {
                                val res = withContext(Dispatchers.IO) {
                                    runCatching { client.openWhatsappChat(newPhone.trim()) }
                                }
                                res.onSuccess { onOpenChat(it) }.onFailure { notice = it.message }
                            }
                        },
                        enabled = newPhone.trim().length >= 8,
                        modifier = Modifier.fillMaxWidth()
                    ) { Text("Buka Chat") }
                }
            }
        }
    }
}

@Composable
internal fun KilatTogetherDialog(
    onDismiss: () -> Unit,
    onSendToken: (String) -> Unit
) {
    var moodText by remember { mutableStateOf("Kangen") }
    var eventTitle by remember { mutableStateOf("") }
    var eventDate by remember { mutableStateOf("2027-06-20") }
    var bucketText by remember { mutableStateOf("") }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Default.Favorite, contentDescription = null, tint = SheetPink)
                Text("Kilat Together")
            }
        },
        text = {
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Button(onClick = { onSendToken("[KILAT:PING]") }, modifier = Modifier.fillMaxWidth()) {
                    Text("Kirim Gentle Ping (Thinking of you)")
                }
                Button(onClick = { onSendToken("[KILAT:SNAP_REQ]") }, modifier = Modifier.fillMaxWidth()) {
                    Text("Minta Live Snap")
                }
                HorizontalDivider()
                OutlinedTextField(value = moodText, onValueChange = { moodText = it }, label = { Text("Status Mood") }, singleLine = true)
                OutlinedButton(
                    onClick = {
                        val exp = System.currentTimeMillis() + 6L * 3_600_000L
                        val clean = moodText.trim().replace("|", " ").ifBlank { "Aktif" }
                        onSendToken("[KILAT:MOOD|heart.fill|$clean|$exp]")
                    },
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Bagikan Mood (6 jam)") }
                HorizontalDivider()
                OutlinedTextField(value = eventTitle, onValueChange = { eventTitle = it }, label = { Text("Judul Countdown (mis. Anniversary)") }, singleLine = true)
                OutlinedTextField(value = eventDate, onValueChange = { eventDate = it }, label = { Text("Tanggal (YYYY-MM-DD)") }, singleLine = true)
                OutlinedButton(
                    onClick = {
                        val t = eventTitle.trim().replace("|", " ")
                        if (t.isNotEmpty()) onSendToken("[KILAT:EVENT|$t|${eventDate.trim()}]")
                    },
                    enabled = eventTitle.isNotBlank(),
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Kirim Countdown") }
                HorizontalDivider()
                OutlinedTextField(value = bucketText, onValueChange = { bucketText = it }, label = { Text("Tambah Bucket List") }, singleLine = true)
                OutlinedButton(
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

internal fun formatDateShort(epochMs: Long): String {
    if (epochMs <= 0L) return ""
    return SimpleDateFormat("dd MMM HH:mm", Locale.getDefault()).format(Date(epochMs))
}
