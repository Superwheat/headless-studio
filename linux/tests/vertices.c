// A vertex buffer bound with a size (as DXVK always does) has to be gone once it is destroyed (Mesa patch 0020).
// Binds and destroys COUNT buffers and compares what the C library has handed out before and after.
//   gcc -O2 -Imesa/include -o vertices vertices.c -ldl && ./vertices lavapipe.so [COUNT]
#include <dlfcn.h>
#include <malloc.h>
#include <stdio.h>
#include <stdlib.h>
#define VK_NO_PROTOTYPES
#include <vulkan/vulkan.h>

#define NEED(x) do { if (!(x)) { fprintf(stderr, "failed: %s\n", #x); exit(2); } } while (0)
#define OK(x) NEED((x) == VK_SUCCESS)
#define FIND(name) PFN_##name name = (PFN_##name)get(instance, #name); NEED(name)

int main(int argc, char **argv)
{
    NEED(argc > 1);
    int count = argc > 2 ? atoi(argv[2]) : 4000;
    void *lib = dlopen(argv[1], RTLD_NOW);
    if (!lib) { fprintf(stderr, "%s\n", dlerror()); return 2; }
    PFN_vkGetInstanceProcAddr get = (PFN_vkGetInstanceProcAddr)dlsym(lib, "vk_icdGetInstanceProcAddr"); NEED(get);
    VkInstance instance = 0;
    FIND(vkCreateInstance);
    VkApplicationInfo app = {VK_STRUCTURE_TYPE_APPLICATION_INFO, .apiVersion = VK_API_VERSION_1_3};
    OK(vkCreateInstance(&(VkInstanceCreateInfo){VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &app}, 0, &instance));
    FIND(vkEnumeratePhysicalDevices); FIND(vkCreateDevice); FIND(vkGetDeviceQueue); FIND(vkDestroyDevice); FIND(vkDestroyInstance);
    FIND(vkCreateBuffer); FIND(vkDestroyBuffer); FIND(vkGetBufferMemoryRequirements); FIND(vkBindBufferMemory);
    FIND(vkAllocateMemory); FIND(vkFreeMemory); FIND(vkCreateCommandPool); FIND(vkDestroyCommandPool); FIND(vkAllocateCommandBuffers);
    FIND(vkBeginCommandBuffer); FIND(vkEndCommandBuffer); FIND(vkCmdBindVertexBuffers2); FIND(vkQueueSubmit); FIND(vkQueueWaitIdle);
    VkPhysicalDevice gpu; uint32_t one = 1;
    NEED(vkEnumeratePhysicalDevices(instance, &one, &gpu) >= 0 && one);
    float priority = 1;
    VkDeviceQueueCreateInfo wanted = {VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueCount = 1, .pQueuePriorities = &priority};
    VkDevice d; VkQueue queue;
    OK(vkCreateDevice(gpu, &(VkDeviceCreateInfo){VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .queueCreateInfoCount = 1, .pQueueCreateInfos = &wanted}, 0, &d));
    vkGetDeviceQueue(d, 0, 0, &queue);
    VkCommandPool pool; VkCommandBuffer cmd;
    OK(vkCreateCommandPool(d, &(VkCommandPoolCreateInfo){VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT}, 0, &pool));
    OK(vkAllocateCommandBuffers(d, &(VkCommandBufferAllocateInfo){VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = pool, .commandBufferCount = 1}, &cmd));

    VkBufferCreateInfo info = {VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = 4096, .usage = VK_BUFFER_USAGE_VERTEX_BUFFER_BIT};
    VkDeviceMemory memory = 0; size_t before = 0;
    for (int i = -100; i < count; i++) {   // the first hundred warm the driver up
        if (!i) before = mallinfo2().uordblks;
        VkBuffer buffer;
        OK(vkCreateBuffer(d, &info, 0, &buffer));
        if (!memory) {
            VkMemoryRequirements need; vkGetBufferMemoryRequirements(d, buffer, &need);
            OK(vkAllocateMemory(d, &(VkMemoryAllocateInfo){VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = need.size}, 0, &memory));
        }
        OK(vkBindBufferMemory(d, buffer, memory, 0));
        OK(vkBeginCommandBuffer(cmd, &(VkCommandBufferBeginInfo){VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO}));
        // twice, so that the second one also replaces what the first one bound
        for (int k = 0; k < 2; k++) vkCmdBindVertexBuffers2(cmd, 0, 1, &buffer, &(VkDeviceSize){64 * k}, &(VkDeviceSize){256}, &(VkDeviceSize){16});
        OK(vkEndCommandBuffer(cmd));
        OK(vkQueueSubmit(queue, 1, &(VkSubmitInfo){VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cmd}, 0));
        OK(vkQueueWaitIdle(queue));
        vkDestroyBuffer(d, buffer, 0);
    }
    long left = (long)(mallinfo2().uordblks - before);
    vkFreeMemory(d, memory, 0); vkDestroyCommandPool(d, pool, 0); vkDestroyDevice(d, 0); vkDestroyInstance(instance, 0);
    printf("%ld bytes left by %d buffers, %.1f each\n", left, count, (double)left / count);
    return left > count * 16L;
}
