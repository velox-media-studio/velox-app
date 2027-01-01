package io.github.veloxmediastudio.velox

import dev.zacsweers.metro.AppScope
import dev.zacsweers.metro.DependencyGraph
import dev.zacsweers.metro.Inject
import dev.zacsweers.metro.Provides
import dev.zacsweers.metro.SingleIn
import dev.zacsweers.metro.createGraphFactory
import io.github.veloxmediastudio.velox.data.InMemoryRecentSearchStorage
import io.github.veloxmediastudio.velox.data.InMemorySortPreferences
import io.github.veloxmediastudio.velox.data.LibraryBrowseStore
import io.github.veloxmediastudio.velox.data.RecentSearchStorage
import io.github.veloxmediastudio.velox.data.SearchModel
import io.github.veloxmediastudio.velox.data.SortPreferencesStore
import io.github.veloxmediastudio.velox.data.model.LibraryBrowseClient
import io.github.veloxmediastudio.velox.data.model.SearchClient
import io.github.veloxmediastudio.velox.di.FallbackClientsFactory
import io.github.veloxmediastudio.velox.di.VeloxClients
import io.github.veloxmediastudio.velox.di.VeloxGraph
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

@Inject
@SingleIn(AppScope::class)
class TestAppCoordinator(
    val libraryStore: LibraryBrowseStore,
    val searchModel: SearchModel,
    val clients: VeloxClients,
)

@DependencyGraph(AppScope::class)
interface TestVeloxGraph {
    val coordinator: TestAppCoordinator
    val libraryStore: LibraryBrowseStore
    val searchModel: SearchModel
    val fallbackFactory: FallbackClientsFactory

    @DependencyGraph.Factory
    interface Factory {
        fun create(
            @Provides scope: CoroutineScope,
            @Provides scenario: String?,
        ): TestVeloxGraph
    }

    @Provides
    @SingleIn(AppScope::class)
    fun provideSortPrefs(): SortPreferencesStore = InMemorySortPreferences

    @Provides
    @SingleIn(AppScope::class)
    fun provideRecentStorage(): RecentSearchStorage = InMemoryRecentSearchStorage()

    @Provides
    @SingleIn(AppScope::class)
    fun provideClients(
        factory: FallbackClientsFactory,
        scenario: String?,
    ): VeloxClients = factory.create(scenario)

    @Provides
    fun provideBrowseClient(clients: VeloxClients): LibraryBrowseClient = clients.browseClient

    @Provides
    fun provideSearchClient(clients: VeloxClients): SearchClient = clients.searchClient

    @Provides
    @SingleIn(AppScope::class)
    fun provideLibraryStore(
        client: LibraryBrowseClient,
        scope: CoroutineScope,
        prefs: SortPreferencesStore,
    ): LibraryBrowseStore = LibraryBrowseStore(client, scope, prefs)

    @Provides
    @SingleIn(AppScope::class)
    fun provideSearchModel(
        client: SearchClient,
        scope: CoroutineScope,
        recents: RecentSearchStorage,
    ): SearchModel = SearchModel(client, scope, recents)
}

class MetroGraphTest {
    @Test
    fun metroGeneratesGraphFactoryWithContributedDebugBindingsAndSingletons() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        try {
            val graph = createGraphFactory<TestVeloxGraph.Factory>().create(scope, "default")
            assertNotNull(graph.coordinator)
            assertNotNull(graph.fallbackFactory)
            // Verify @SingleIn(AppScope::class) returns identical singleton instances
            assertSame(graph.libraryStore, graph.coordinator.libraryStore)
            assertSame(graph.searchModel, graph.coordinator.searchModel)
            // Verify Debug @ContributesTo(AppScope::class) wired Sample clients without reflection
            assertTrue(
                "Expected SampleLibraryClient via @ContributesTo",
                graph.coordinator.clients.libraryClient is io.github.veloxmediastudio.velox.sample.SampleLibraryClient,
            )
            assertTrue(
                "Expected SampleLibraryBrowseClient via @ContributesTo",
                graph.coordinator.clients.browseClient is io.github.veloxmediastudio.velox.sample.SampleLibraryBrowseClient,
            )
            // Verify main production VeloxGraph factory was also generated at compile time
            assertNotNull(createGraphFactory<VeloxGraph.Factory>())
        } finally {
            scope.cancel()
        }
    }
}
